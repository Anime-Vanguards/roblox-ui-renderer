-- Turned 9-slices with a UICorner and under a UIGradient, and turned Pixelated images whose edges sit on texel
-- boundaries inside the texture (an ImageRect crop, a Tile, slices): the anti-aliasing strip outside such an edge
-- carries the edge's own coordinate, and a client's point sampler gives that boundary to the texel above it.
-- compare: --viewport 1200x900 --time 0.2 --background 20,20,26
return function(Target)
	local Stone = "rbxasset://textures/ui/LegacyRbxGui/StoneBlockSide.png"
	local Motor = "rbxasset://textures/ui/Motor.png"
	local Glow = "rbxasset://textures/ui/Lobby/Buttons/glow_nine_slice.png"
	local Select = "rbxasset://textures/ui/SelectionBox.png"
	local Cells = {
		{ "Round8", Select, 150, 95, 20, { ScaleType = "Slice", Center = Rect.new(19, 19, 43, 43), Corner = 8 } },
		{ "Round24", Stone, 120, 80, -13, { ScaleType = "Slice", Center = Rect.new(8, 8, 24, 24), SliceScale = 2, Corner = 24 } },
		{ "RoundGlow", Glow, 130, 100, 33, { ScaleType = "Slice", Center = Rect.new(60, 60, 96, 96), SliceScale = 0.6, Corner = 12 } },
		{ "Gradient", Select, 150, 95, 15, { ScaleType = "Slice", Center = Rect.new(19, 19, 43, 43), Gradient = true } },
		{ "GradientStone", Stone, 110, 70, -24, { ScaleType = "Slice", Center = Rect.new(8, 8, 24, 24), SliceScale = 2, Gradient = true } },
		{ "PixRect", Motor, 90, 90, 20, { Pixelated = true, RectOffset = Vector2.new(4, 4), RectSize = Vector2.new(8, 8) } },
		{ "PixRect2", Motor, 100, 60, -35, { Pixelated = true, RectOffset = Vector2.new(2, 6), RectSize = Vector2.new(12, 6) } },
		{ "PixTile", Motor, 110, 80, 12, { Pixelated = true, ScaleType = "Tile", TileSize = UDim2.fromOffset(32, 32) } },
		{ "PixSlice2", Stone, 120, 75, 27, { Pixelated = true, ScaleType = "Slice", Center = Rect.new(8, 8, 24, 24), SliceScale = 2 } },
		{ "PixSlice45", Motor, 90, 90, 45, { Pixelated = true, ScaleType = "Slice", Center = Rect.new(4, 4, 12, 12), SliceScale = 4 } },
		{ "PixPlain", Motor, 96, 64, -17, { Pixelated = true } },
		{ "SliceSmall", Select, 70, 50, 38, { ScaleType = "Slice", Center = Rect.new(19, 19, 43, 43), SliceScale = 0.5 } },
	}
	for Index, Cell in Cells do
		local Name, Image, W, H, Angle, P = table.unpack(Cell)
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
		if P.ScaleType then
			L.ScaleType = Enum.ScaleType[P.ScaleType]
		end
		if P.Center then
			L.SliceCenter = P.Center
		end
		if P.SliceScale then
			L.SliceScale = P.SliceScale
		end
		if P.TileSize then
			L.TileSize = P.TileSize
		end
		if P.RectOffset then
			L.ImageRectOffset = P.RectOffset
			L.ImageRectSize = P.RectSize
		end
		if P.Pixelated then
			L.ResampleMode = Enum.ResamplerMode.Pixelated
		end
		if P.Corner then
			local C = Instance.new("UICorner")
			C.CornerRadius = UDim.new(0, P.Corner)
			C.Parent = L
		end
		if P.Gradient then
			local G = Instance.new("UIGradient")
			G.Color = ColorSequence.new(Color3.fromRGB(255, 120, 120), Color3.fromRGB(120, 160, 255))
			G.Rotation = 30
			G.Parent = L
		end
		L.Parent = Target
	end
end
