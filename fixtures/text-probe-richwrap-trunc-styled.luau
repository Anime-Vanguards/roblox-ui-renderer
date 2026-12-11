-- Wrapped rich TextTruncate with styled runs (bold, italic, a colour, a larger <font size>) in boxes 22 px tall (one
-- line at SourceSans 16), AtEnd and SplitWord, widths 10 .. 160 local px (step 6). The ellipsis after a cut takes the
-- run of the glyph before it, as on an unwrapped rich line (text/layout.rs truncate_wrapped_rich).
-- r-interface compare --fixture fixtures/text-probe-richwrap-trunc-styled.luau --viewport 1560x1048 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Texts = {
		"<b>Guild Halls</b> of the Northern Reach",
		"A <i>somewhat</i> longer label text",
		"Hi <font color=\"#FF8080\">there</font> friend",
		"<font size=\"20\">Super</font>califragilistic",
		"aaaa <b>bbbb</b> cccc",
	}
	local Row = 0
	for T, Text in Texts do
		for _, Mode in { "AtEnd", "SplitWord" } do
			local X = 4
			for Width = 10, 160, 6 do
				if X + Width > 1556 then
					Row += 1
					X = 4
				end
				local L = Instance.new("TextLabel")
				L.Name = `S_{T}_{Mode}_{Width}`
				L.Position = UDim2.fromOffset(X, 4 + Row * 52)
				L.Size = UDim2.fromOffset(Width, 22)
				L.BackgroundTransparency = 1
				L.TextColor3 = Color3.new(1, 1, 1)
				L.FontFace = Face
				L.TextSize = 16
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.TextYAlignment = Enum.TextYAlignment.Top
				L.Text = Text
				L.TextWrapped = true
				L.RichText = true
				L.TextTruncate = Enum.TextTruncate[Mode]
				L.Parent = Target
				X += Width + 6
			end
			Row += 1
		end
	end
end
