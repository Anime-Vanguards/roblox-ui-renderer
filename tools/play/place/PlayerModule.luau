-- The Play place's own controls (tools/play/README.md), in place of Roblox's PlayerModule: a client keeps a place's own
-- PlayerModule, so these run on a Roblox client and in r-interface play alike, and public CI needs nothing from a Studio install.
-- They use the engine calls Roblox's ControlModule and CameraModule use: ContextActionService bindings, render-step
-- bindings, Player:Move relative to the camera, Humanoid.Jump, MouseBehavior and the mouse's deltas, the wheel.
--   W A S D / arrows / the left thumbstick walk; Space / ButtonA jumps;
--   the camera follows the character from behind; a right-drag turns it, the wheel zooms, L locks the mouse to the centre.
local Players = game:GetService("Players")
local ContextActionService = game:GetService("ContextActionService")
local RunService = game:GetService("RunService")
local UserInputService = game:GetService("UserInputService")
local Me = Players.LocalPlayer

local Keys = { forward = 0, back = 0, left = 0, right = 0 }
local Stick = Vector2.zero

local function Humanoid()
	local Model = Me.Character
	return Model and Model:FindFirstChildOfClass("Humanoid")
end

local function Bind(Name, ...)
	ContextActionService:BindActionAtPriority("PlayMove" .. Name, function(_, State)
		Keys[Name] = if State == Enum.UserInputState.Begin then 1 else 0
		return Enum.ContextActionResult.Pass
	end, false, Enum.ContextActionPriority.Default.Value, ...)
end
Bind("forward", Enum.KeyCode.W, Enum.KeyCode.Up)
Bind("back", Enum.KeyCode.S, Enum.KeyCode.Down)
Bind("left", Enum.KeyCode.A, Enum.KeyCode.Left)
Bind("right", Enum.KeyCode.D, Enum.KeyCode.Right)
ContextActionService:BindActionAtPriority("PlayJump", function(_, State)
	local Target = Humanoid()
	if State == Enum.UserInputState.Begin and Target then
		Target.Jump = true
	end
	return Enum.ContextActionResult.Pass
end, false, Enum.ContextActionPriority.Default.Value, Enum.KeyCode.Space, Enum.KeyCode.ButtonA)

local Yaw, Pitch, Distance = 0, -0.35, 12
local Turning = false

UserInputService.InputBegan:Connect(function(Input, Sunk)
	if Sunk then
		return
	end
	if Input.UserInputType == Enum.UserInputType.MouseButton2 then
		Turning = true
		UserInputService.MouseBehavior = Enum.MouseBehavior.LockCurrentPosition
	elseif Input.KeyCode == Enum.KeyCode.L then
		UserInputService.MouseBehavior = if UserInputService.MouseBehavior == Enum.MouseBehavior.LockCenter then Enum.MouseBehavior.Default else Enum.MouseBehavior.LockCenter
	end
end)
UserInputService.InputEnded:Connect(function(Input)
	if Input.UserInputType == Enum.UserInputType.MouseButton2 and Turning then
		Turning = false
		UserInputService.MouseBehavior = Enum.MouseBehavior.Default
	end
end)
UserInputService.InputChanged:Connect(function(Input, Sunk)
	if Input.UserInputType == Enum.UserInputType.MouseMovement then
		if Turning or UserInputService.MouseBehavior == Enum.MouseBehavior.LockCenter then
			Yaw -= Input.Delta.X * 0.008
			Pitch = math.clamp(Pitch - Input.Delta.Y * 0.008, -1.4, 1.4)
		end
	elseif Input.UserInputType == Enum.UserInputType.MouseWheel and not Sunk then
		Distance = math.clamp(Distance - Input.Position.Z * 2, 2, 40)
	elseif Input.KeyCode == Enum.KeyCode.Thumbstick1 then
		local At = Vector2.new(Input.Position.X, Input.Position.Y)
		Stick = if At.Magnitude > 0.2 then At else Vector2.zero
	end
end)

-- Each frame: the move, relative to the camera, as ControlModule hands it to Player:Move
RunService:BindToRenderStep("PlayControls", Enum.RenderPriority.Input.Value, function()
	local Move = Vector3.new(Keys.right - Keys.left + Stick.X, 0, Keys.back - Keys.forward - Stick.Y)
	if Move.Magnitude > 1 then
		Move = Move.Unit
	end
	Me:Move(Move, true)
end)

-- Then the camera, behind the character's root at Distance, turned by Yaw and Pitch
RunService:BindToRenderStep("PlayCamera", Enum.RenderPriority.Camera.Value, function()
	local Model = Me.Character
	local Root = Model and Model:FindFirstChild("HumanoidRootPart")
	if not Root then
		return
	end
	local Camera = workspace.CurrentCamera
	local Focus = CFrame.new(Root.Position + Vector3.new(0, 1.5, 0))
	Camera.CFrame = Focus * CFrame.Angles(0, Yaw, 0) * CFrame.Angles(Pitch, 0, 0) * CFrame.new(0, 0, Distance)
	Camera.Focus = Focus
end)

Me:SetAttribute("PlayControls", true)
return {}
