-- Text line tops a hair below a half device pixel: SourceSansPro 14 "Hd" labels whose line top lands e GUI px below
-- k + 0.5 device px, e = 0.00090 .. 0.0011325 GUI px in 32 steps (two rows of 16), in a set per device scale (3, 1, 1.5,
-- 2; at another scale a set's tops are nowhere near a half pixel) for TextYAlignment Top, Center and Bottom. A 0.747
-- client rounds a line top as an alignment anchor, up from 0.001 GUI px below the half in float32 (render/text.rs
-- line_top), not with a frame edge's margin of 4/15/256 = 0.00104 GUI px: every label at 1x, 1.5x, 2x and 3x.
-- compare: --viewport 1200x660 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Holder = Instance.new("Frame")
	Holder.Name = "Holder"
	Holder.BackgroundTransparency = 1
	Holder.Size = UDim2.fromOffset(1000, 1000)
	Holder.Parent = Target
	local Aligns = { Enum.TextYAlignment.Top, Enum.TextYAlignment.Center, Enum.TextYAlignment.Bottom }
	local Row = 0
	for SetIndex, Scale in { 3, 1, 1.5, 2 } do
		for _, Align in Aligns do
			for Half = 0, 1 do
				Row += 1
				local BaseY = 12 + (Row - 1) * 26
				local N = math.floor(BaseY * Scale)
				local TextH = math.floor(14 * Scale)
				local BoxH = 20
				local Offset = 0
				if Align == Enum.TextYAlignment.Center then
					Offset = (BoxH * Scale - TextH) / 2
				elseif Align == Enum.TextYAlignment.Bottom then
					Offset = BoxH * Scale - TextH
				end
				for Column = 0, 15 do
					local Step = Half * 16 + Column
					local E = 0.0009 + Step * 0.0000075
					local TopDevice = N + 0.5 - E * Scale
					local BoxTop = (TopDevice - Offset) / Scale
					local Whole = math.floor(BoxTop)
					local L = Instance.new("TextLabel")
					L.Name = string.format("S%d_%s_%02d", SetIndex, Align.Name, Step)
					L.BackgroundTransparency = 1
					L.TextColor3 = Color3.new(1, 1, 1)
					L.FontFace = Face
					L.TextSize = 14
					L.Text = "Hd"
					L.TextXAlignment = Enum.TextXAlignment.Left
					L.TextYAlignment = Align
					L.Position = UDim2.new(0, 6 + Column * 74, (BoxTop - Whole) / 1000, Whole)
					L.Size = UDim2.fromOffset(40, BoxH)
					L.Parent = Holder
				end
			end
		end
	end
end
