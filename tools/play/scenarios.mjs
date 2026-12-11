// The Play scenarios (tools/play/README.md): loading and checking scenarios.json and causes.json, the input events in
// r-interface play's session shapes, the job a Roblox client runs for a capture, and how a step's two lines compare. run.mjs
// (r-interface play's side), the capture (the client's side) and the parity page's collect.mjs use these.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { slug } from '../parity-page/render.mjs';

export const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
export const HERE = join(ROOT, 'tools', 'play');
export const PLACES = { playground: 'tools/play/places/playground.rbxlx', 'roblox-scripts': 'tools/play/places/roblox-scripts.rbxlx' };
// What a scenario may need beyond r-interface play itself: a feature play doesn't have yet, or something public CI lacks
export const NEEDS = {
	sound: 'not built: r-interface play plays no sound yet',
	players: 'not built: r-interface play runs one client',
	'r-object': 'needs r-object',
	studio: 'needs Studio',
};
const DEVICES = ['desktop', 'touch'];
const EVENT_KINDS = ['key', 'mouse', 'wheel', 'pad', 'button', 'stick', 'touch', 'text', 'act'];

export const id = (s) => `${s.group}/${s.name}`;
// A capture's file: data/studio/play/<group>/<name>.json, both as folder names
export const captureFile = (s) => join('data', 'studio', 'play', slug(s.group), `${slug(s.name)}.json`);

// The probes probes.luau defines (`function Probe.<name>(`)
export function probeNames(source = readFileSync(join(HERE, 'probes.luau'), 'utf8')) {
	return new Set([...source.matchAll(/^function Probe\.(\w+)\(/gm)].map((m) => m[1]));
}

// Checks scenarios.json's content; returns the problems found
export function checkScenarios(file, probes = probeNames()) {
	const problems = [];
	if (!Array.isArray(file?.groups) || !Array.isArray(file?.scenarios)) return ['scenarios.json needs groups and scenarios'];
	const seen = new Set();
	for (const s of file.scenarios) {
		const where = `scenario ${s?.group}/${s?.name}`;
		if (!file.groups.includes(s?.group)) { problems.push(`${where}: no group ${s?.group} in groups`); continue; }
		if (typeof s.name !== 'string' || !s.name) { problems.push(`${where}: no name`); continue; }
		// (two names with one folder name would share a capture file)
		const key = `${slug(s.group)}/${slug(s.name)}`;
		if (seen.has(key)) problems.push(`${where}: appears twice`);
		seen.add(key);
		if (s.place !== undefined && !PLACES[s.place]) problems.push(`${where}: no place ${s.place}`);
		if (s.device !== undefined && !DEVICES.includes(s.device)) problems.push(`${where}: no device ${s.device}`);
		if (s.needs !== undefined && !NEEDS[s.needs]) problems.push(`${where}: needs ${s.needs}, which is none of ${Object.keys(NEEDS).join(', ')}`);
		if (s.viewport !== undefined && !(Array.isArray(s.viewport) && s.viewport.length === 2 && s.viewport.every((n) => Number.isInteger(n) && n > 0))) problems.push(`${where}: bad viewport`);
		if (!Number.isInteger(s.frames) || s.frames < 1) problems.push(`${where}: bad frames`);
		for (const e of s.events ?? []) {
			// (a mouse button's `button` is its number; a gamepad's is the button's name)
			const kinds = EVENT_KINDS.filter((k) => e[k] !== undefined && !(k === 'button' && e.mouse !== undefined));
			if (!Number.isInteger(e.f) || e.f < 1 || e.f > s.frames || kinds.length !== 1) problems.push(`${where}: bad event ${JSON.stringify(e)}`);
		}
		const frames = (s.events ?? []).map((e) => e.f);
		if (frames.some((f, i) => i > 0 && f < frames[i - 1])) problems.push(`${where}: events out of order`);
		if (!Array.isArray(s.steps) || s.steps.length === 0) { problems.push(`${where}: no steps`); continue; }
		const labels = new Set();
		for (const step of s.steps) {
			if (typeof step.label !== 'string' || !step.label || labels.has(step.label)) problems.push(`${where}: a step without a label of its own`);
			labels.add(step.label);
			if (!Number.isInteger(step.f) || step.f < 0 || step.f > s.frames) problems.push(`${where}: step ${step.label} at a bad frame`);
			if (step.frame === true) { if (s.needs !== 'r-object') problems.push(`${where}: a frame step needs r-object`); continue; }
			if (!probes.has(step.probe)) problems.push(`${where}: step ${step.label} has no probe ${step.probe}`);
			if (step.tol !== undefined && !(typeof step.tol === 'number' && step.tol >= 0)) problems.push(`${where}: step ${step.label} has a bad tolerance`);
		}
	}
	return problems;
}

export function loadScenarios() {
	const file = JSON.parse(readFileSync(join(HERE, 'scenarios.json'), 'utf8'));
	const problems = checkScenarios(file);
	if (problems.length) throw new Error(`tools/play/scenarios.json:\n  ${problems.join('\n  ')}`);
	return file;
}

// The line in scenarios.json that names a scenario (its results page links there)
export function scenarioLine(s, text = readFileSync(join(HERE, 'scenarios.json'), 'utf8')) {
	const lines = text.split('\n');
	// (the line with its group, its name on it or on one of the next two)
	const index = lines.findIndex((line, i) => line.includes(`"group": ${JSON.stringify(s.group)}`) && lines.slice(i, i + 3).some((next) => next.includes(`"name": ${JSON.stringify(s.name)}`)));
	return index < 0 ? undefined : index + 1;
}

// A step's line: its label, then what its probe read (or a frame step's verdict)
export const stepLine = (step, value) => `${step.label}: ${value}`;
// A frame step's line when the frames are the same
export const SAME_FRAME = 'identical to r-object video';

// Whether r-interface play's line reads as the client's: the same text, and each number within the step's tolerance
export function sameLine(roblox, ours, tol = 0) {
	if (typeof ours !== 'string') return false;
	if (roblox === ours) return true;
	if (!tol) return false;
	const NUMBER = /-?\d+(?:\.\d+)?/g;
	const words = (line) => line.split(NUMBER);
	const numbers = (line) => (line.match(NUMBER) ?? []).map(Number);
	const [wa, wb] = [words(roblox), words(ours)];
	const [na, nb] = [numbers(roblox), numbers(ours)];
	return wa.length === wb.length && wa.every((w, i) => w === wb[i]) && na.length === nb.length && na.every((n, i) => Math.abs(n - nb[i]) <= tol + 1e-9);
}

// A scenario event in r-interface play's session shapes (docs/live-preview.md), or null for one with none (a gamepad's connect:
// r-interface's first gamepad event connects it) or one that is no input (an act)
export function rInterfaceEvent(e) {
	if (e.key !== undefined) return { type: 'key', key: e.key, down: e.down };
	if (e.mouse === 'move') return { type: 'move', x: e.x, y: e.y };
	if (e.mouse === 'delta') return { type: 'move', dx: e.dx, dy: e.dy };
	if (e.mouse === 'down' || e.mouse === 'up') return { type: e.mouse, button: e.button, x: e.x, y: e.y };
	if (e.wheel !== undefined) return { type: 'wheel', x: e.x, y: e.y, notches: e.wheel };
	if (e.button !== undefined) return { type: 'key', key: e.button, down: e.down };
	if (e.stick !== undefined) return { type: 'stick', stick: e.stick, x: e.x, y: e.y };
	if (e.touch !== undefined) return { type: e.state === 'begin' ? 'down' : e.state === 'end' ? 'up' : 'move', x: e.x, y: e.y, finger: e.touch };
	if (e.text !== undefined) return { type: 'text', text: e.text };
	return null;
}

const lua = (value) => (typeof value === 'string' ? JSON.stringify(value) : Array.isArray(value) ? `{${value.map(lua).join(', ')}}` : String(value));
const luaTable = (object) => `{${Object.entries(object).map(([k, v]) => `${k} = ${lua(v)}`).join(', ')}}`;

// The job a Roblox client runs for a capture (at identity 8): frame 0 the first render step at which Probe.ready()
// holds, each frame's probes read in a render step bound after every other (after the camera's), both logs marked read
// after frame 0's, and each event sent through VirtualInputManager at the Heartbeat before its frame. It returns the
// steps' lines. clockOn and clockOff are Lua the job runs before the scenario and after it: the capture's client puts
// itself on a frame clock there, so that a frame is a frame however long it takes to draw.
export function clientJob(s, { probes = readFileSync(join(HERE, 'probes.luau'), 'utf8'), clockOn = '', clockOff = '' } = {}) {
	const events = (s.events ?? []).map((e) => luaTable(e)).join(',\n\t');
	const steps = s.steps.map((step) => luaTable({ f: step.f, probe: step.probe, label: step.label, args: step.args ?? [] })).join(',\n\t');
	return `${probes}
local VIM = game:GetService("VirtualInputManager")
local RunService = game:GetService("RunService")
${clockOn}
local EVENTS = {
	${events}
}
local STEPS = {
	${steps}
}
local FRAMES = ${s.frames}
local Frame, Waited, Done = -1, 0, false
local Lines = {}
local function Send(E)
	if E.act then
		Probe.act(E.act)
	elseif E.key then
		VIM:SendKeyEvent(E.down, Enum.KeyCode[E.key], false, game)
	elseif E.mouse == "move" then
		VIM:SendMouseMoveEvent(E.x, E.y, game)
	elseif E.mouse == "delta" then
		VIM:SendMouseMoveDeltaEvent(E.dx, E.dy, game)
	elseif E.mouse == "down" or E.mouse == "up" then
		VIM:SendMouseButtonEvent(E.x, E.y, E.button - 1, E.mouse == "down", game, 0)
	elseif E.wheel then
		for _ = 1, math.abs(E.wheel) do
			VIM:SendMouseWheelEvent(E.x, E.y, E.wheel > 0, game)
		end
	elseif E.pad == "connect" then
		VIM:HandleGamepadConnect(0)
	elseif E.button then
		VIM:HandleGamepadButtonInput(0, Enum.KeyCode[E.button], if E.down then 1 else 0)
	elseif E.stick then
		VIM:HandleGamepadAxisInput(0, if E.stick == 2 then Enum.KeyCode.Thumbstick2 else Enum.KeyCode.Thumbstick1, E.x, E.y, 0)
	elseif E.touch then
		VIM:SendTouchEvent(E.touch, if E.state == "begin" then Enum.UserInputState.Begin.Value elseif E.state == "end" then Enum.UserInputState.End.Value else Enum.UserInputState.Change.Value, E.x, E.y)
	elseif E.text then
		VIM:SendTextInputCharacterEvent(E.text, game)
	end
end
local GuiService = game:GetService("GuiService")
RunService:BindToRenderStep("PlayScenario", Enum.RenderPriority.Last.Value + 1, function()
	if Frame < 0 then
		-- (and the top bar is built: the client's core scripts build it a second or two after it joins, where r-interface play
		-- has it from the start; after 15 s the scenario goes on without it, and its inset reads so)
		if not Probe.ready() or (GuiService.TopbarInset.Height == 0 and Waited < 900) then
			return
		end
		Frame = 0
	else
		Frame += 1
	end
	for Index, Step in STEPS do
		if Step.f == Frame then
			local Ok, Value = pcall(Probe[Step.probe], table.unpack(Step.args))
			Lines[Index] = Step.label .. ": " .. (if Ok then tostring(Value) else "error " .. tostring(Value))
		end
	end
	if Frame == 0 then
		-- (what the boot logged is read: a step's log starts at frame 0)
		Probe.log("client")
		Probe.log("server")
	end
	if Frame >= FRAMES then
		Done = true
	end
end)
local Next = 1
local Beat = RunService.Heartbeat:Connect(function()
	Waited += 1
	while Frame >= 0 and Next <= #EVENTS and EVENTS[Next].f <= Frame + 1 do
		Send(EVENTS[Next])
		Next += 1
	end
end)
while not Done and Waited < 7200 do
	task.wait()
end
RunService:UnbindFromRenderStep("PlayScenario")
Beat:Disconnect()
${clockOff}
local Out = {}
for Index, Step in STEPS do
	Out[Index] = Lines[Index] or (Step.label .. ": not reached")
end
return Out
`;
}

// causes.json: { "<group>/<name>": { "<step label>": [{ engine, category, group, case? }] } }. Returns the problems with
// its own side: a scenario or step that does not exist, or a malformed cause.
export function checkCauses(causes, file) {
	const problems = [];
	const byId = new Map(file.scenarios.map((s) => [id(s), s]));
	for (const [key, steps] of Object.entries(causes)) {
		const s = byId.get(key);
		if (!s) { problems.push(`causes.json: no scenario ${key}`); continue; }
		for (const [label, list] of Object.entries(steps)) {
			if (!s.steps.some((step) => step.label === label)) problems.push(`causes.json: ${key} has no step "${label}"`);
			if (!Array.isArray(list) || list.length === 0) { problems.push(`causes.json: ${key} / ${label}: no causes`); continue; }
			for (const c of list) {
				if (!c || !['r-engine', 'r-object', 'r-interface'].includes(c.engine) || typeof c.category !== 'string' || typeof c.group !== 'string' || (c.case !== undefined && typeof c.case !== 'string')) problems.push(`causes.json: ${key} / ${label}: bad cause ${JSON.stringify(c)}`);
			}
		}
	}
	return problems;
}

export function loadCauses(file) {
	const path = join(HERE, 'causes.json');
	const causes = existsSync(path) ? JSON.parse(readFileSync(path, 'utf8')) : {};
	const problems = checkCauses(causes, file);
	if (problems.length) throw new Error(problems.join('\n'));
	return causes;
}
