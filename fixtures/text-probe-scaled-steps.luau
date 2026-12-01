-- Plain TextScaled steps: "Hg" at TextSize 6, 14 and 40 in boxes 1.5 to 6 px tall (the pick does not depend on the
-- TextSize); SourceSansPro and LegacyArial in boxes 6 to 30 px tall (LegacyArial, drawn at 1.5 x its TextSize, steps by
-- whole px of the line too); boxes 2 to 12 px tall under UIScale 2 and 1.3; LegacyArial "Hello world" in boxes 10 to 150
-- wide. A 0.747 client's TextBounds: data/studio/text-scaled-sizes.json (layout/tests.rs text_scaled_sizes_match_a_client).
-- compare: --viewport 1200x900 --time 0.2 --background 0,0,0
return function(Target)
	local Faces = {
		SSP = Font.new("rbxasset://fonts/families/SourceSansPro.json"),
		LA = Font.new("rbxasset://fonts/families/LegacyArial.json"),
	}
	local X, Y, RowH = 4, 4, 0
	local function Place(CellW, CellH)
		if X + CellW > 1196 then
			X = 4
			Y += RowH
			RowH = 0
		end
		local P = UDim2.fromOffset(X, Y)
		X += CellW
		RowH = math.max(RowH, CellH)
		return P
	end
	local function NewRow()
		X = 4
		Y += RowH + 4
		RowH = 0
	end
	local function Label(Name, Face, Text, Size)
		local L = Instance.new("TextLabel")
		L.Name = Name
		L.BackgroundTransparency = 1
		L.TextColor3 = Color3.new(1, 1, 1)
		L.FontFace = Faces[Face]
		L.TextSize = Size
		L.TextWrapped = true
		L.TextScaled = true
		L.TextXAlignment = Enum.TextXAlignment.Left
		L.TextYAlignment = Enum.TextYAlignment.Top
		L.Text = Text
		return L
	end
	-- P: TextSize 6, 14, 40 in boxes 1.5 .. 6 tall
	for _, Face in { "SSP", "LA" } do
		for _, Size in { 6, 14, 40 } do
			for I = 0, 18 do
				local H = 1.5 + I * 0.25
				local L = Label(string.format("P_%s_t%d_h%02d", Face, Size, I), Face, "Hg", Size)
				L.Size = UDim2.fromOffset(200, H)
				L.Position = Place(60, 8)
				L.Parent = Target
			end
			NewRow()
		end
	end
	-- S: boxes 6 .. 30 tall, TextSize 14
	for _, Face in { "SSP", "LA" } do
		for I = 0, 48 do
			local H = 6 + I * 0.5
			local L = Label(string.format("S_%s_h%02d", Face, I), Face, "Hg", 14)
			L.Size = UDim2.fromOffset(200, H)
			L.Position = Place(100, 32)
			L.Parent = Target
		end
		NewRow()
	end
	-- Q: under UIScale 2 and 1.3, boxes 2 .. 12 tall after the UIScale
	for _, Face in { "SSP", "LA" } do
		for SI, S in { 2, 1.3 } do
			for I = 0, 20 do
				local H = 2 + I * 0.5
				local Holder = Instance.new("Frame")
				Holder.Name = string.format("Q_%s_s%d_h%02d", Face, SI, I)
				Holder.BackgroundTransparency = 1
				Holder.Size = UDim2.fromOffset(100 / S, H / S)
				Holder.Position = Place(104, 14)
				Holder.Parent = Target
				local Scaler = Instance.new("UIScale")
				Scaler.Scale = S
				Scaler.Parent = Holder
				local L = Label("L", Face, "Hg", 14)
				L.Size = UDim2.fromScale(1, 1)
				L.Parent = Holder
			end
			NewRow()
		end
	end
	-- R: LegacyArial "Hello world" in boxes 10 .. 150 wide, 100 tall
	for I = 0, 28 do
		local W = 10 + I * 5
		local L = Label(string.format("R_LA_w%02d", I), "LA", "Hello world", 14)
		L.Size = UDim2.fromOffset(W, 100)
		L.Position = Place(W + 4, 104)
		L.Parent = Target
	end
end
