-- Touch gesture boundaries: where a pan, a flick (TouchDrag / TouchSwipe), a pinch and a rotation begin.
local Cases = {}
local function Add(P, K, E)
	P[K] = P[K] or {}
	table.insert(P[K], E)
end
local function Case(Label, Build, After)
	local P = {}
	Build(P)
	table.insert(Cases, { label = Label, plan = P, after = After or 30 })
end
-- pan start: one move of D px (or of (DX, DY)), held, then lifted
for _, D in { { 10.9, 0 }, { 10.95, 0 }, { 10.96, 0 }, { 11, 0 }, { 7.74, 7.74 }, { 7.75, 7.75 } } do
	Case(string.format("pan start %g,%g", D[1], D[2]), function(P)
		Add(P, 1, { 1, 0, 300, 300 })
		Add(P, 3, { 1, 1, 300 + D[1], 300 + D[2] })
		Add(P, 6, { 1, 2, 300 + D[1], 300 + D[2] })
	end)
end
-- flick: 12 moves of V px a frame, lifted at once
for _, V in { 3.3, 3.5, 3.53, 3.54, 3.6, 4 } do
	Case("flick " .. V, function(P)
		local X = 200
		Add(P, 1, { 1, 0, X, 300 })
		for I = 1, 12 do
			X += V
			Add(P, 1 + I, { 1, 1, X, 300 })
		end
		Add(P, 14, { 1, 2, X, 300 })
	end)
end
-- pinch start: the second finger moves D px away, in one move
for _, D in { 9.9, 10, 10.1, -9.9, -10.1 } do
	Case("pinch start " .. D, function(P)
		Add(P, 1, { 1, 0, 300, 300 })
		Add(P, 1, { 2, 0, 400, 300 })
		Add(P, 3, { 2, 1, 400 + D, 300 })
		Add(P, 6, { 1, 2, 300, 300 })
		Add(P, 6, { 2, 2, 400 + D, 300 })
	end)
end
-- rotate start: the first finger right of the second, turned A degrees about their middle in one move
for _, A in { 4.9, 5.1, -4.9, -5.1 } do
	Case("rotate start " .. A, function(P)
		Add(P, 1, { 1, 0, 500, 300 })
		Add(P, 1, { 2, 0, 300, 300 })
		local R = math.rad(A)
		Add(P, 3, { 1, 1, 400 + 100 * math.cos(R), 300 + 100 * math.sin(R) })
		Add(P, 3, { 2, 1, 400 - 100 * math.cos(R), 300 - 100 * math.sin(R) })
		Add(P, 6, { 1, 2, 400 + 100 * math.cos(R), 300 + 100 * math.sin(R) })
		Add(P, 6, { 2, 2, 400 - 100 * math.cos(R), 300 - 100 * math.sin(R) })
	end)
end
-- pan samples: a move every frame for 20 frames at 10 px, then two at 40 px, lifted at once (which samples count)
Case("pan window", function(P)
	local X = 100
	Add(P, 1, { 1, 0, X, 300 })
	for I = 1, 20 do
		X += 10
		Add(P, 1 + I, { 1, 1, X, 300 })
	end
	X += 40
	Add(P, 22, { 1, 1, X, 300 })
	X += 40
	Add(P, 23, { 1, 1, X, 300 })
	Add(P, 24, { 1, 2, X, 300 })
end)
return Cases
