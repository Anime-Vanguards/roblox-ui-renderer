-- Plain wrapped TextTruncate cut inside a word (TM5): text-probe-wrapcut.luau's labels one line tall (16 px), with 22 px
-- free below each box. White on black, left / top aligned; labels named R_<text>_<mode>_<width>.
-- compare: --viewport 1560x1528 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Texts = { "A somewhat longer label text", "Guild Halls of the Northern Reach", "aaaa bbbb cccc", "Supercalifragilistic", "Hi there friend" }
	local Row = 0
	for T, Text in Texts do
		for _, Mode in { "AtEnd", "SplitWord" } do
			local X = 4
			for Width = 10, 160, 3 do
				if X + Width > 1556 then
					Row += 1
					X = 4
				end
				local L = Instance.new("TextLabel")
				L.Name = `R_{T}_{Mode}_{Width}`
				L.Position = UDim2.fromOffset(X, 4 + Row * 38)
				L.Size = UDim2.fromOffset(Width, 16)
				L.BackgroundTransparency = 1
				L.TextColor3 = Color3.new(1, 1, 1)
				L.FontFace = Face
				L.TextSize = 16
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.TextYAlignment = Enum.TextYAlignment.Top
				L.Text = Text
				L.TextWrapped = true
				L.RichText = false
				L.TextTruncate = Enum.TextTruncate[Mode]
				L.Parent = Target
				X += Width + 6
			end
			Row += 1
		end
	end
end
