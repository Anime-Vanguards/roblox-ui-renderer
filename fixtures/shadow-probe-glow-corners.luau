-- UIShadow probe: the corners of a glow one device px wide. A SourceSans "I" (TextSize 100, clear, red shadow on black)
-- under UIScale 0.56, 1.12, 2.24 and 3 (1.5, 3, 6 and 8 device px a texel at 1.5x; 3, 6, 12 and 16 at 3x) at BlurRadius 1
-- and 3: the field's 0.5 contour at each device scale. At 3x BlurRadius 1 (W = 1 px) the client rounds the stem's
-- corners more than the field's bilinear contour (notes/images.md, U08).
-- compare --viewport 620x780 --time 0.3 --background 0,0,0
return function(Target)
	local Scales = { 0.56, 1.12, 2.24, 3 }
	local X = 10
	for Row, Blur in { 1, 3 } do
		X = 10
		for _, S in Scales do
			local W = 100 * S * 0.75
			local L = Instance.new("TextLabel")
			L.Position = UDim2.fromOffset(X, 10 + (Row - 1) * 390)
			L.Size = UDim2.fromOffset(W / S, 380 / S)
			L.BackgroundTransparency = 1
			L.BorderSizePixel = 0
			L.Text = "I"
			L.TextColor3 = Color3.new(0, 0, 1)
			L.TextTransparency = 1
			L.FontFace = Font.fromEnum(Enum.Font.SourceSans)
			L.TextSize = 100
			L.TextYAlignment = Enum.TextYAlignment.Top
			local Sh = Instance.new("UIShadow")
			Sh.Mode = Enum.ApplyShadowMode.Text
			Sh.Color = Color3.new(1, 0, 0)
			Sh.BlurRadius = UDim.new(0, Blur)
			Sh.Parent = L
			local U = Instance.new("UIScale")
			U.Scale = S
			U.Parent = L
			L.Parent = Target
			X += W + 10
		end
	end
end
