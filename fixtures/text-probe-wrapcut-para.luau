-- Wrapped TextTruncate across paragraphs, plain and rich (EMPTY-LINE-FIT): truncated wrapped text keeps a line below
-- the box whose top is within it when that line starts a paragraph and has glyphs (plain) or is an empty paragraph
-- (rich), and cuts it as the last line. Four texts, SourceSans 16 in boxes one line (16 px) and two (36) tall, AtEnd
-- and SplitWord, widths 10 .. 100 (step 6). White on black, left / top aligned; labels named
-- P_<text>_<mode>_<height>_<width> (plain) and R_... (rich).
-- compare: --viewport 1560x1960 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Texts = { "A\nsomewhat longer label", "Hi there\nfriend of mine", "aaaa\nbbbb cccc", "A somewhat\n\nlonger label" }
	local Row = 0
	for T, Text in Texts do
		for _, Rich in { false, true } do
		for _, Mode in { "AtEnd", "SplitWord" } do
			for _, H in { 16, 36 } do
				local X = 4
				for Width = 10, 100, 6 do
					local L = Instance.new("TextLabel")
					L.Name = `{Rich and "R" or "P"}_{T}_{Mode}_{H}_{Width}`
					L.Position = UDim2.fromOffset(X, 4 + Row * 60)
					L.Size = UDim2.fromOffset(Width, H)
					L.BackgroundTransparency = 1
					L.TextColor3 = Color3.new(1, 1, 1)
					L.FontFace = Face
					L.TextSize = 16
					L.TextXAlignment = Enum.TextXAlignment.Left
					L.TextYAlignment = Enum.TextYAlignment.Top
					L.Text = Text
					L.TextWrapped = true
					L.RichText = Rich
					L.TextTruncate = Enum.TextTruncate[Mode]
					L.Parent = Target
					X += Width + 6
				end
				Row += 1
			end
		end
		end
	end
end
