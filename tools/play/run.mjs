#!/usr/bin/env node
// Plays the Play scenarios (tools/play/README.md) in r-interface play and writes what each step read, for the parity page's
// Play category (tools/parity-page/collect.mjs compares it with the client's captures):
//
//   node tools/play/run.mjs --engine <r-interface> --out <records>/play.json [--only <group/name>,...]
//       [--roblox-content <Studio's content folder>] [--r-object <r-object>] [--keep <dir>] [--online]
//
// Each scenario is an `r-interface play <place> --headless --session` of its own at 60 frames a second, offline unless
// --online. Frame 0 is the first frame after which Probe.ready() holds; then each frame's events go in with its step and
// each step's probe is read after its frame (the session's eval on the client), as the capture's job (scenarios.mjs clientJob) reads them on a client;
// both logs are marked read after frame 0's steps.
// A scenario that needs what this run lacks (Roblox's player scripts without --roblox-content, r-object's video without
// --r-object, a feature r-interface play does not have yet) gets a note, or its first step says what is missing.
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateSync } from 'node:zlib';
import { HERE, NEEDS, PLACES, ROOT, SAME_FRAME, id, loadScenarios, rInterfaceEvent, stepLine } from './scenarios.mjs';

const USAGE = 'usage: run.mjs --engine <r-interface> --out <play.json> [--only <group/name>,...] [--roblox-content <dir>] [--r-object <r-object>] [--keep <dir>] [--online]';
const READY_FRAMES = 1800;
const TIMEOUT_MS = 240_000;

// One r-interface play session: send(command) resolves with its reply
function session(engine, argv, env) {
	const child = spawn(engine, ['play', ...argv], { cwd: ROOT, env, stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true });
	let buffer = '', stderr = '';
	const waiting = [];
	const exited = new Promise((done) => child.once('close', (code) => done(code)));
	child.on('error', (error) => { stderr += String(error.message); });
	child.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-8000); });
	child.stdout.on('data', (chunk) => {
		buffer += chunk;
		let at;
		while ((at = buffer.indexOf('\n')) >= 0) {
			const line = buffer.slice(0, at).trim();
			buffer = buffer.slice(at + 1);
			if (!line.startsWith('@@R-INTERFACE ')) continue;
			let reply;
			try { reply = JSON.parse(line.slice('@@R-INTERFACE '.length)); } catch { continue; }
			waiting.shift()?.(reply);
		}
	});
	const next = () => new Promise((done, fail) => {
		const timer = setTimeout(() => fail(new Error('no reply in time')), TIMEOUT_MS);
		waiting.push((reply) => { clearTimeout(timer); done(reply); });
		exited.then((code) => { clearTimeout(timer); fail(new Error(`r-interface play exited (${code}): ${lastLine(stderr)}`)); });
	});
	return {
		ready: next(),
		send(command) {
			const reply = next();
			child.stdin.write(`${JSON.stringify(command)}\n`);
			return reply;
		},
		async close() {
			try { child.stdin.write('{"cmd":"quit"}\n'); child.stdin.end(); } catch { /* gone already */ }
			const timer = setTimeout(() => child.kill(), 20_000);
			await exited;
			clearTimeout(timer);
		},
		stderr: () => stderr,
	};
}

const lastLine = (text) => String(text).trim().split(/\r?\n/).filter(Boolean).at(-1)?.slice(0, 300) ?? '';

// Whether this r-interface has `play` at all: r-interface play answers `play --help` as "r-interface play: ...", a build before it with
// r-interface's own usage
export function hasPlay(engine) {
	const result = spawnSync(engine, ['play', '--help'], { cwd: ROOT, encoding: 'utf8', timeout: 60_000, windowsHide: true });
	return !result.error && /\br-interface play\b/.test(`${result.stdout}\n${result.stderr}`);
}

async function evalClient(play, source) {
	const reply = await play.send({ cmd: 'eval', side: 'client', source });
	if (reply.type === 'error') throw new Error(reply.message);
	if (reply.status !== 'ok') return { error: reply.message ?? reply.status };
	return { value: reply.values?.[0] };
}

const short = (text) => String(text).replace(/\s+/g, ' ').slice(0, 240);

// Plays one scenario; returns its steps' lines (null for a step never reached) or { note } / { error }
async function play(s, opts, probes) {
	if (s.needs === 'studio' && !opts.robloxContent) return { note: NEEDS.studio };
	if (s.needs === 'r-object' && !opts.rObject) return { note: NEEDS["r-object"] };
	const viewport = (s.viewport ?? [1280, 720]).join('x');
	const out = mkdtempSync(join(opts.keep ?? tmpdir(), 'play-'));
	const argv = [PLACES[s.place ?? 'playground'], '--headless', '--session', '--fps', '60', '--viewport', viewport, '--out', out];
	if (s.device === 'touch') argv.push('--device', 'touch');
	if (!opts.online && s.needs !== 'studio') argv.push('--offline');
	const env = { ...process.env };
	if (opts.robloxContent) env.R_INTERFACE_ROBLOX_CONTENT = opts.robloxContent;
	const lines = s.steps.map(() => null);
	const game = session(opts.engine, argv, env);
	try {
		const ready = await game.ready;
		if (ready.type !== 'ready') return { error: short(ready.message ?? JSON.stringify(ready)) };
		const features = new Set(ready.features ?? []);
		if ((s.needs === 'sound' || s.needs === 'players') && !features.has(s.needs)) {
			lines[0] = stepLine(s.steps[0], NEEDS[s.needs]);
			return { lines };
		}
		const probe = async (call) => evalClient(game, `${probes}\nreturn ${call}`);
		let frames = 0;
		for (;; frames++) {
			const ready = await probe('Probe.ready()');
			if (ready.value === true) break;
			if (frames >= READY_FRAMES) return { lines: [stepLine(s.steps[0], `never ready: ${ready.error ? short(ready.error) : 'no character, log or controls'} after ${READY_FRAMES} frames`), ...lines.slice(1)] };
			await game.send({ cmd: 'step', frames: 1 });
		}
		if (s.needs === 'r-object') await game.send({ cmd: 'record', action: 'start' });
		const shots = [];
		const read = async (frame) => {
			for (const [index, step] of s.steps.entries()) {
				if (step.f !== frame) continue;
				if (step.frame) {
					const file = join(out, `world-${frame}.png`);
					const shot = await game.send({ cmd: 'screenshot', layer: 'world', file });
					shots.push({ index, file, time: shot.time });
					continue;
				}
				const call = `Probe.${step.probe}(${(step.args ?? []).map((a) => JSON.stringify(a)).join(', ')})`;
				const result = await probe(call);
				lines[index] = stepLine(step, result.error ? `error ${short(result.error)}` : String(result.value));
			}
		};
		await read(0);
		// (what the boot logged is read: a step's log starts at frame 0, as in the capture's job)
		await probe('Probe.log("client"), Probe.log("server")');
		for (let frame = 1; frame <= s.frames; frame++) {
			const now = (s.events ?? []).filter((e) => e.f === frame);
			for (const e of now.filter((e) => e.act)) await probe(`Probe.act(${JSON.stringify(e.act)})`);
			const reply = await game.send({ cmd: 'step', frames: 1, events: now.map(rInterfaceEvent).filter(Boolean) });
			if (reply.type === 'error') throw new Error(reply.message);
			await read(frame);
		}
		if (shots.length) await compareFrames(game, shots, s, lines, out, opts);
		return { lines };
	} catch (error) {
		const first = lines.findIndex((line) => line === null);
		if (first < 0) return { lines };
		lines[first] = stepLine(s.steps[first], `error ${short(error.message)}`);
		return { lines };
	} finally {
		await game.close();
		if (!opts.keep) rmSync(out, { recursive: true, force: true });
	}
}

// A frame step: the world r-interface play drew at that frame against `r-object video`'s frame of the run's recording at that moment
async function compareFrames(game, shots, s, lines, out, opts) {
	const recording = join(out, 'recording');
	await game.send({ cmd: 'record', action: 'stop', out: recording });
	const viewport = (s.viewport ?? [1280, 720]).join('x');
	const video = join(out, 'video');
	mkdirSync(video, { recursive: true });
	const result = spawnSync(opts.rObject, ['video', join(recording, 'scene.rbxm'), '--playback', join(recording, 'playback.json'), '--camera-track', join(recording, 'camera.json'),
		'--keep-default-camera', '--times', shots.map((shot) => shot.time).join(','), '--size', viewport, '--format', 'png', '--no-service', '--out', video],
	{ env: { ...process.env, R_OBJECT_NO_GUIS: 'screen' }, encoding: 'utf8', timeout: 600_000, windowsHide: true });
	const frames = result.status === 0 ? listPngs(join(video, 'frames')) : [];
	for (const [k, shot] of shots.entries()) {
		const step = s.steps[shot.index];
		if (!frames[k]) { lines[shot.index] = stepLine(step, `r-object video drew no frame: ${short(lastLine(result.stderr || result.stdout))}`); continue; }
		const differ = differingPixels(shot.file, frames[k]);
		lines[shot.index] = stepLine(step, differ === 0 ? SAME_FRAME : `${differ} pixels differ from r-object video's`);
	}
}

const listPngs = (dir) => readdirSync(dir).filter((f) => f.endsWith('.png')).sort().map((f) => join(dir, f));

// Pixels whose colour differs between two PNGs (a size apart: all of them)
function differingPixels(a, b) {
	const read = (file) => decodePng(readFileSync(file));
	const [x, y] = [read(a), read(b)];
	if (x.width !== y.width || x.height !== y.height) return x.width * x.height;
	let differ = 0;
	for (let i = 0; i < x.data.length; i += 4) if (x.data[i] !== y.data[i] || x.data[i + 1] !== y.data[i + 1] || x.data[i + 2] !== y.data[i + 2]) differ++;
	return differ;
}

// A minimal PNG decoder for 8-bit RGB/RGBA, non-interlaced (what r-interface and r-object write)
function decodePng(bytes) {
	let at = 8, width = 0, height = 0, type = 0;
	const parts = [];
	while (at < bytes.length) {
		const length = bytes.readUInt32BE(at);
		const kind = bytes.toString('ascii', at + 4, at + 8);
		const body = bytes.subarray(at + 8, at + 8 + length);
		if (kind === 'IHDR') { width = body.readUInt32BE(0); height = body.readUInt32BE(4); type = body[9]; }
		else if (kind === 'IDAT') parts.push(body);
		at += 12 + length;
	}
	const channels = type === 6 ? 4 : 3;
	const raw = inflateSync(Buffer.concat(parts));
	const stride = width * channels;
	const out = Buffer.alloc(width * height * 4);
	let prev = Buffer.alloc(stride);
	for (let row = 0; row < height; row++) {
		const filter = raw[row * (stride + 1)];
		const line = Buffer.from(raw.subarray(row * (stride + 1) + 1, (row + 1) * (stride + 1)));
		for (let i = 0; i < stride; i++) {
			const left = i >= channels ? line[i - channels] : 0, up = prev[i], corner = i >= channels ? prev[i - channels] : 0;
			const p = left + up - corner, pa = Math.abs(p - left), pb = Math.abs(p - up), pc = Math.abs(p - corner);
			const predict = [0, left, up, (left + up) >> 1, pa <= pb && pa <= pc ? left : pb <= pc ? up : corner][filter];
			line[i] = (line[i] + predict) & 255;
		}
		for (let x = 0; x < width; x++) {
			for (let c = 0; c < 3; c++) out[(row * width + x) * 4 + c] = line[x * channels + c];
			out[(row * width + x) * 4 + 3] = channels === 4 ? line[x * channels + 3] : 255;
		}
		prev = line;
	}
	return { width, height, data: out };
}

async function main(argv) {
	const opts = {};
	for (let i = 0; i < argv.length; i++) {
		const key = argv[i].replace(/^--/, '');
		if (key === 'online') { opts.online = true; continue; }
		if (!['engine', 'out', 'only', 'roblox-content', 'r-object', 'keep'].includes(key) || argv[i + 1] === undefined) throw new Error(`${USAGE} (bad argument ${argv[i]})`);
		opts[key.replace(/-(\w)/g, (_, c) => c.toUpperCase())] = argv[++i];
	}
	if (!opts.engine || !opts.out) throw new Error(USAGE);
	opts.engine = resolve(opts.engine);
	if (!existsSync(opts.engine)) throw new Error(`run: no ${opts.engine}`);
	if (opts.keep) mkdirSync(opts.keep, { recursive: true });
	const file = loadScenarios();
	const probes = readFileSync(join(HERE, 'probes.luau'), 'utf8');
	const only = opts.only ? new Set(opts.only.split(',')) : null;
	const record = { schema: 1, scenarios: {} };
	const built = hasPlay(opts.engine);
	for (const s of file.scenarios) {
		if (only && !only.has(id(s))) continue;
		const started = Date.now();
		const result = built ? await play(s, opts, probes) : { error: 'r-interface play is not built' };
		record.scenarios[id(s)] = result;
		const shown = result.note ?? result.error ?? `${result.lines.filter((l) => l !== null).length} / ${s.steps.length} steps read`;
		console.log(`${id(s)}: ${shown} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
	}
	mkdirSync(join(opts.out, '..'), { recursive: true });
	writeFileSync(opts.out, `${JSON.stringify(record, null, '\t')}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	main(process.argv.slice(2)).catch((error) => { console.error(error.message); process.exit(1); });
}
