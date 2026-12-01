-- Rich TextScaled with a <font size> run, second set: "Ab<font size=S>cd</font>" with runs larger (30 .. 60) and smaller
-- (12 .. 20) than the label's TextSize 24 in boxes 30 to 75 px tall (each run laid out at round(S x N / reference) whole
-- unscaled px, text/richtext.rs scaled_run); a larger run under a UITextSizeConstraint, scaled and not (MaxTextSize 30,
-- 20, 50: the runs clamp to it); wrapped boxes whose lines end in larger spaces (W_*, open).
-- compare: --viewport 1200x900 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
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
	local function Cell(Name, Text, W, H, Options)
		Options = Options or {}
		local L = Instance.new("TextLabel")
		L.Name = Name
		L.BackgroundTransparency = 1
		L.TextColor3 = Color3.new(1, 1, 1)
		L.FontFace = Face
		L.TextSize = Options.Size or 24
		L.RichText = true
		L.TextWrapped = true
		L.TextScaled = not Options.Unscaled
		L.TextXAlignment = Enum.TextXAlignment.Left
		L.TextYAlignment = Enum.TextYAlignment.Top
		L.Text = Text
		L.Size = UDim2.fromOffset(W, H)
		L.Position = Place(math.min(W, 400) + 4, H + 2)
		if Options.Max then
			local C = Instance.new("UITextSizeConstraint")
			C.MaxTextSize = Options.Max
			C.Parent = L
		end
		L.Parent = Target
	end
	for _, S in { 30, 36, 40, 48, 60, 12, 16, 20 } do
		for I = 0, 3 do
			local H = 30 + I * 15
			Cell(string.format("G_%d_h%d", S, I), `Ab<font size="{S}">cd</font>`, 210, H)
		end
	end
	for I, Max in { 30, 20, 50 } do
		Cell(string.format("M_%d", I), `Ab<font size="40">cd</font>`, 210, 60, { Max = Max })
		Cell(string.format("Mu_%d", I), `Ab<font size="40">cd</font>`, 210, 60, { Max = Max, Unscaled = true })
		Cell(string.format("Mn_%d", I), `Ab<font size="12">cd</font>`, 210, 60, { Max = Max, Unscaled = true })
	end
	for I, W in { 90, 120, 150 } do
		Cell(string.format("W_%d", I), `Hello there<font size="40">  </font>world`, W, 80)
		Cell(string.format("Wc_%d", I), `Hello there <font size="40">cd</font> world`, W, 80)
	end
end
