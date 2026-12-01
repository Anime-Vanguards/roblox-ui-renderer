-- Turned 9-slices held out from image-probe-turnslice: an opaque 32 px stone, a 16 px Motor magnified by
-- SliceScale 3, a 156 px glow at ImageTransparency 0.3, a Pixelated slice, borders larger than the image (they
-- shrink), a negative SliceScale, a slice in a turned parent and one inside a CanvasGroup.
-- compare: --viewport 1200x900 --time 0.2 --background 20,20,26
return function(Target)
	local Stone = "rbxasset://textures/ui/LegacyRbxGui/StoneBlockSide.png"
	local Motor = "rbxasset://textures/ui/Motor.png"
	local Glow = "rbxasset://textures/ui/Lobby/Buttons/glow_nine_slice.png"
	local Cells = {
		{ "Stone15", Stone, Rect.new(8, 8, 24, 24), 90, 60, 15, {} },
		{ "Stone33", Stone, Rect.new(8, 8, 24, 24), 120, 47, 33, { SliceScale = 2 } },
		{ "Stone71", Stone, Rect.new(4, 10, 20, 26), 70, 85, -71, {} },
		{ "StoneMin", Stone, Rect.new(8, 8, 24, 24), 61, 37, 9, { SliceScale = 0.6 } },
		{ "Motor10", Motor, Rect.new(2, 2, 14, 14), 100, 70, 10, { SliceScale = 3 } },
		{ "Motor30", Motor, Rect.new(2, 2, 14, 14), 75, 75, 30, { SliceScale = 3 } },
		{ "MotorPix", Motor, Rect.new(2, 2, 14, 14), 90, 66, 20, { SliceScale = 3, ResampleMode = Enum.ResamplerMode.Pixelated } },
		{ "Glow12", Glow, Rect.new(60, 60, 96, 96), 140, 90, 12, { ImageTransparency = 0.3 } },
		{ "Glow25", Glow, Rect.new(60, 60, 96, 96), 110, 110, 25, { SliceScale = 0.5 } },
		{ "GlowTint", Glow, Rect.new(60, 60, 96, 96), 150, 60, -8, { ImageColor3 = Color3.fromRGB(120, 255, 160) } },
		{ "Shrink", Stone, Rect.new(12, 12, 20, 20), 30, 22, 17, { SliceScale = 2 } },
		{ "Negative", Stone, Rect.new(8, 8, 24, 24), 60, 60, 22, { SliceScale = -0.5 } },
	}
	for Index, Cell in Cells do
		local Name, Image, Center, W, H, Angle, Props = table.unpack(Cell)
		local Column, Row = (Index - 1) % 5, (Index - 1) // 5
		local L = Instance.new("ImageLabel")
		L.Name = Name
		L.AnchorPoint = Vector2.new(0.5, 0.5)
		L.Position = UDim2.fromOffset(110 + Column * 230, 110 + Row * 220)
		L.Size = UDim2.fromOffset(W, H)
		L.Rotation = Angle
		L.BackgroundTransparency = 1
		L.BorderSizePixel = 0
		L.Image = Image
		L.ScaleType = Enum.ScaleType.Slice
		L.SliceCenter = Center
		for Key, Value in Props do
			(L :: any)[Key] = Value
		end
		L.Parent = Target
	end
	-- A slice turned inside a turned parent
	local Parent = Instance.new("Frame")
	Parent.Name = "Parent"
	Parent.Position = UDim2.fromOffset(640, 560)
	Parent.Size = UDim2.fromOffset(160, 120)
	Parent.Rotation = 10
	Parent.BackgroundTransparency = 1
	Parent.Parent = Target
	local Child = Instance.new("ImageLabel")
	Child.Name = "Nested"
	Child.Position = UDim2.fromOffset(20, 20)
	Child.Size = UDim2.fromOffset(120, 80)
	Child.Rotation = 15
	Child.BackgroundTransparency = 1
	Child.Image = Glow
	Child.ScaleType = Enum.ScaleType.Slice
	Child.SliceCenter = Rect.new(60, 60, 96, 96)
	Child.SliceScale = 0.7
	Child.Parent = Parent
	-- A turned slice inside a CanvasGroup's texture
	local Group = Instance.new("CanvasGroup")
	Group.Name = "Group"
	Group.Position = UDim2.fromOffset(860, 530)
	Group.Size = UDim2.fromOffset(220, 180)
	Group.BackgroundTransparency = 1
	Group.Parent = Target
	local InGroup = Instance.new("ImageLabel")
	InGroup.Name = "InGroup"
	InGroup.AnchorPoint = Vector2.new(0.5, 0.5)
	InGroup.Position = UDim2.fromOffset(110, 90)
	InGroup.Size = UDim2.fromOffset(150, 95)
	InGroup.Rotation = 20
	InGroup.BackgroundTransparency = 1
	InGroup.Image = "rbxasset://textures/ui/SelectionBox.png"
	InGroup.ScaleType = Enum.ScaleType.Slice
	InGroup.SliceCenter = Rect.new(19, 19, 43, 43)
	InGroup.Parent = Group
end
