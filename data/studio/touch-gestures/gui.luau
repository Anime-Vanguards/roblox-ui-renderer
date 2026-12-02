-- Touch gestures on GuiObjects: what a handler and Active change. Objects (screen 800x600): P Frame not Active, handlers;
-- Q Frame Active, none; R Frame Active, handlers; T TextButton, none; U TextButton, a TouchTap handler only; V Frame Active,
-- handlers, holding W Frame Active, none; X Frame not Active, handlers, holding Y TextButton, handlers; Z ScrollingFrame,
-- handlers. (input::tests::touch_gestures_reach_guiobjects_like_a_client builds them.)
local Cases = {}
local function Add(P, K, E)
	P[K] = P[K] or {}
	table.insert(P[K], E)
end
local function Case(Label, Build, After)
	local P = {}
	Build(P)
	table.insert(Cases, { label = Label, plan = P, after = After or 40 })
end
local function Path(P, F, S, X, Y, N, DX, DY, Hold)
	Add(P, S, { F, 0, X, Y })
	for I = 1, N do
		X += DX
		Y += DY
		Add(P, S + I, { F, 1, X, Y })
	end
	if Hold then
		Add(P, S + N + 1 + Hold, { F, 2, X, Y })
	end
end
local Spots = {
	P = { 125, 125 }, Q = { 325, 125 }, R = { 525, 125 }, T = { 710, 125 }, U = { 125, 325 },
	W = { 350, 350 }, V = { 270, 270 }, Y = { 570, 320 }, X = { 700, 420 }, Z = { 150, 530 },
}
for _, Name in { "P", "Q", "R", "T", "U", "W", "V", "Y", "X", "Z" } do
	local X, Y = Spots[Name][1], Spots[Name][2]
	Case("tap " .. Name, function(P)
		Path(P, 1, 1, X, Y, 0, 0, 0, 1)
	end)
	Case("press " .. Name, function(P)
		Path(P, 1, 1, X, Y, 0, 0, 0, 34)
	end)
	Case("swipe " .. Name, function(P)
		Path(P, 1, 1, X, Y, 3, 0, -12, 0)
	end)
end
Case("pan R out", function(P)
	Path(P, 1, 1, 525, 125, 8, 0, 25, 0)
end)
Case("pan into R", function(P)
	Path(P, 1, 1, 525, 330, 8, 0, -25, 0)
end)
Case("pan R to Q", function(P)
	Path(P, 1, 1, 470, 125, 6, -25, 0, 0)
end)
Case("pinch R", function(P)
	Path(P, 1, 1, 510, 125, 5, -4, 0, 0)
	Path(P, 2, 1, 540, 125, 5, 4, 0, 0)
end)
Case("pinch R and Q", function(P)
	Path(P, 1, 1, 525, 125, 5, 5, 0, 0)
	Path(P, 2, 1, 325, 125, 5, -5, 0, 0)
end)
Case("pinch Q and R", function(P)
	Path(P, 1, 1, 325, 125, 5, -5, 0, 0)
	Path(P, 2, 1, 525, 125, 5, 5, 0, 0)
end)
Case("rotate R", function(P)
	Add(P, 1, { 1, 0, 555, 125 })
	Add(P, 1, { 2, 0, 495, 125 })
	for I = 1, 5 do
		local A = math.rad(8 * I)
		Add(P, 1 + I, { 1, 1, 525 + 30 * math.cos(A), 125 + 30 * math.sin(A) })
		Add(P, 1 + I, { 2, 1, 525 - 30 * math.cos(A), 125 - 30 * math.sin(A) })
	end
	Add(P, 7, { 1, 2, 525 + 30 * math.cos(math.rad(40)), 125 + 30 * math.sin(math.rad(40)) })
	Add(P, 7, { 2, 2, 525 - 30 * math.cos(math.rad(40)), 125 - 30 * math.sin(math.rad(40)) })
end)
Case("tap R and Q", function(P)
	Path(P, 1, 1, 525, 125, 0, 0, 0, 1)
	Path(P, 2, 1, 325, 125, 0, 0, 0, 1)
end)
Case("tap Q and R", function(P)
	Path(P, 1, 1, 325, 125, 0, 0, 0, 1)
	Path(P, 2, 1, 525, 125, 0, 0, 0, 1)
end)
return Cases
