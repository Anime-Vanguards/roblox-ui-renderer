-- Text blend probe (2): as text-probe-blend-italic in two more colour schemes, (90, 200, 130) on (180, 60, 40) and white
-- at TextTransparency 0.4 on black, at the same places as its two (the glyphs white on black give each pixel's alpha).
-- Each row: all glyphs, the even ones, the odd ones; the last row of each scheme is upright text (control).
-- compare --viewport 1200x900 --time 0.3 --background 0,0,0
return function(Target)
	local Families = { "Bangers", "FredokaOne" }
	local Sizes = { 15, 16, 35, 49 }
	local Schemes = {
		{ Text = Color3.fromRGB(90, 200, 130), Alt = "rgb(90,200,129)", Main = "rgb(90,200,130)", Back = Color3.fromRGB(180, 60, 40), Fade = 0 },
		{ Text = Color3.fromRGB(255, 255, 255), Alt = "rgb(255,255,254)", Main = "rgb(255,255,255)", Back = Color3.fromRGB(0, 0, 0), Fade = 0.4 },
	}
	local Text = "Itgjpy Wf4fj"
	local Glyphs = {}
	for _, C in utf8.codes(Text) do
		table.insert(Glyphs, utf8.char(C))
	end
	local function Masked(Scheme, Keep, Italic)
		local Parts = {}
		for I, G in Glyphs do
			local Colour = if I % 2 == 0 then Scheme.Alt else Scheme.Main
			if Keep == nil or I % 2 == Keep then
				table.insert(Parts, `<font color="{Colour}">{G}</font>`)
			else
				table.insert(Parts, `<font color="{Colour}" transparency="1">{G}</font>`)
			end
		end
		local Body = table.concat(Parts)
		return if Italic then "<i>" .. Body .. "</i>" else Body
	end
	local Y = 4
	for S, Scheme in Schemes do
		local Rows = {}
		for _, Size in Sizes do
			for F, Family in Families do
				table.insert(Rows, { Size = Size, Family = Family, F = F, Italic = true })
			end
		end
		table.insert(Rows, { Size = 35, Family = "Bangers", F = 1, Italic = false })
		for _, Row in Rows do
			local H = math.ceil(Row.Size * 1.3)
			if H % 2 == 1 then
				H += 1
			end
			for V, Keep in { false, 0, 1 } do
				local L = Instance.new("TextLabel")
				L.Name = string.format("C%dS%dF%d%sV%d", S + 2, Row.Size, Row.F, if Row.Italic then "" else "U", V)
				L.BackgroundColor3 = Scheme.Back
				L.BorderSizePixel = 0
				L.TextColor3 = Scheme.Text
				L.TextTransparency = Scheme.Fade
				L.TextSize = Row.Size
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.Position = UDim2.fromOffset(6 + (V - 1) * 398, Y)
				L.Size = UDim2.fromOffset(392, H)
				L.FontFace = Font.new("rbxasset://fonts/families/" .. Row.Family .. ".json")
				L.RichText = true
				L.Text = Masked(Scheme, if Keep == false then nil else Keep, Row.Italic)
				L.Parent = Target
			end
			Y += H + 2
		end
	end
end
