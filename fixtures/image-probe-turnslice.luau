-- Turned 9-slices: a client draws each part of a turned image as a turned quad of its own, with its own
-- anti-aliasing strip, in row order (top left, top, top right, left, centre, ...), so the strips overlap the parts
-- beside them and stick out past the image's edge at every seam. SelectionBox.png (the gamepad highlight's texture,
-- a semi-transparent glow) sliced (19, 19, 43, 43) at four angles, stretched (one quad) at the same angles, smaller,
-- and tinted. Measured in a 0.747 sim client (notes/images.md "Turned 9-slices").
-- compare: --viewport 1200x900 --time 0.2 --background 20,20,26
return function(Target)
	local Angles = { 0, 7, 20, 45 }
	local Rows = {
		{ Name = "Slice", Image = "rbxasset://textures/ui/SelectionBox.png", Slice = true, W = 163, H = 103 },
		{ Name = "Stretch", Image = "rbxasset://textures/ui/SelectionBox.png", Slice = false, W = 163, H = 103 },
		{ Name = "SliceSmall", Image = "rbxasset://textures/ui/SelectionBox.png", Slice = true, W = 101, H = 63 },
		{ Name = "SliceTint", Image = "rbxasset://textures/ui/SelectionBox.png", Slice = true, W = 163, H = 103, Color = true },
	}
	for R, Row in Rows do
		for I, Angle in Angles do
			local L = Instance.new("ImageLabel")
			L.Name = `{Row.Name}_{Angle}`
			L.AnchorPoint = Vector2.new(0.5, 0.5)
			L.Position = UDim2.fromOffset(150 + (I - 1) * 290, 110 + (R - 1) * 215)
			L.Size = UDim2.fromOffset(Row.W, Row.H)
			L.Rotation = Angle
			L.BackgroundTransparency = 1
			L.BorderSizePixel = 0
			L.Image = Row.Image
			if Row.Color then
				L.ImageColor3 = Color3.fromRGB(255, 200, 120)
			end
			if Row.Slice then
				L.ScaleType = Enum.ScaleType.Slice
				L.SliceCenter = Rect.new(19, 19, 43, 43)
			end
			L.Parent = Target
		end
	end
end
