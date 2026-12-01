-- Tiny text: plain and rich TextScaled "Hg" in boxes 0.5 to 8 logical px tall (steps of 0.125, 80 wide) and 0.5 to 10.25
-- wide (steps of 0.25, 60 tall) in SourceSansPro, LegacyArial and FredokaOne; TextSize 1, 2, 3 and 5 under UIScale 0.1 ..
-- 1, plain and rich; TextScaled under UIScale 0.1, 0.25 and 0.5. A 0.747 client's TextScaled starts its search at a
-- line 3 px tall and otherwise takes a 1 px line (never 2), in whole px of the size drawn (LegacyArial too), and a size
-- a UIScale floors to 0 draws nothing (text/measure.rs, text/layout.rs scaled_text_size; data/studio/text-scaled-sizes.json).
-- compare: --viewport 1200x900 --time 0.2 --background 0,0,0
return function(Target)
	local Faces = {
		SSP = Font.new("rbxasset://fonts/families/SourceSansPro.json"),
		LA = Font.new("rbxasset://fonts/families/LegacyArial.json"),
		FO = Font.new("rbxasset://fonts/families/FredokaOne.json"),
	}
	local FaceOrder = { "SSP", "LA", "FO" }
	local X, Y, RowH = 4, 4, 0
	local function Place(W, H, CellW, CellH)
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
	local function NewRow(Gap)
		X = 4
		Y += RowH + (Gap or 4)
		RowH = 0
	end
	local function Label(Name, Face, Text, Rich, Scaled, Size)
		local L = Instance.new("TextLabel")
		L.Name = Name
		L.BackgroundTransparency = 1
		L.TextColor3 = Color3.new(1, 1, 1)
		L.FontFace = Faces[Face]
		L.TextSize = Size or 14
		L.RichText = Rich
		L.TextWrapped = Scaled
		L.TextScaled = Scaled
		L.TextXAlignment = Enum.TextXAlignment.Left
		L.TextYAlignment = Enum.TextYAlignment.Top
		L.Text = Text
		return L
	end
	-- A: plain TextScaled, height sweep; C: the same rich (SourceSansPro)
	for _, Spec in { { "A", false, FaceOrder }, { "C", true, { "SSP" } } } do
		for _, Face in Spec[3] do
			for I = 0, 60 do
				local H = 0.5 + I * 0.125
				local L = Label(string.format("%s_%s_h%02d", Spec[1], Face, I), Face, "Hg", Spec[2], true)
				L.Size = UDim2.fromOffset(80, H)
				L.Position = Place(80, H, 92, 10)
				L.Parent = Target
			end
			NewRow()
		end
	end
	-- B: plain TextScaled, width sweep
	for _, Face in FaceOrder do
		for I = 0, 39 do
			local W = 0.5 + I * 0.25
			local L = Label(string.format("B_%s_w%02d", Face, I), Face, "Hg", false, true)
			L.Size = UDim2.fromOffset(W, 60)
			L.Position = Place(W, 60, 28, 62)
			L.Parent = Target
		end
		NewRow()
	end
	-- D: TextSize 1, 2, 3, 5 under UIScale 0.1 .. 1 (unscaled text), plain and rich
	local Scales = { 0.1, 0.2, 0.25, 0.3, 0.4, 0.5, 0.6, 0.7, 0.75, 0.8, 0.9, 1 }
	for _, Face in { "SSP", "LA" } do
		for _, Rich in { false, true } do
			for _, Size in { 1, 2, 3, 5 } do
				for I, S in Scales do
					local Holder = Instance.new("Frame")
					Holder.Name = string.format("D_%s_%s_t%d_s%02d", Face, Rich and "r" or "p", Size, I)
					Holder.BackgroundTransparency = 1
					Holder.Size = UDim2.fromOffset(40, 10)
					Holder.Position = Place(40, 10, 24, 8)
					Holder.Parent = Target
					local Scaler = Instance.new("UIScale")
					Scaler.Scale = S
					Scaler.Parent = Holder
					local L = Label("L", Face, "Hg", Rich, false, Size)
					L.Size = UDim2.fromOffset(40, 10)
					L.Parent = Holder
				end
			end
			NewRow()
		end
	end
	-- E: TextScaled under UIScale 0.1, 0.25, 0.5: boxes 2 .. 12 px tall before the UIScale, plain and rich
	for _, Rich in { false, true } do
		for I, S in { 0.1, 0.25, 0.5 } do
			for J, H in { 2, 3, 4, 6, 8, 12 } do
				local Holder = Instance.new("Frame")
				Holder.Name = string.format("E_%s_s%d_h%d", Rich and "r" or "p", I, J)
				Holder.BackgroundTransparency = 1
				Holder.Size = UDim2.fromOffset(80, H)
				Holder.Position = Place(80, H, 44, 8)
				Holder.Parent = Target
				local Scaler = Instance.new("UIScale")
				Scaler.Scale = S
				Scaler.Parent = Holder
				local L = Label("L", "SSP", "Hg", Rich, true)
				L.Size = UDim2.fromOffset(80, H)
				L.Parent = Holder
			end
		end
	end
end
