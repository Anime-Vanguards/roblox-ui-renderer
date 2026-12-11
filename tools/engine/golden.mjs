#!/usr/bin/env node
// Engine regression check against golden output (notes/rust-engine.md, Verification). The golden data
// is the engine's output recorded when it was verified identical to the Luau reference runtime
// (2026-09-27, tools/engine/diff.mjs over every corpus below) and after each Studio-verified change
// since. Every run of the engine must reproduce it exactly: an intended change is re-recorded with
// --write only once Studio comparisons (r-interface compare) show it is right.
//
//   node tools/engine/golden.mjs [--corpus fixtures,stories,compares,live | --all] [--fast]
//        [--filter text] [--jobs N] [--timeout s] [--verbose] [--rerun] [--write] [--freeze] [--no-batch]
//        [--no-threads] [--check-digests] [--inputs <dir>] [--out <dir>] [--recorded <dir>] [--manifest <file>]
//
//   --corpus   fixtures: fixtures/*.luau and tools/engine/probes/*.luau in edit and play mode (a
//                fixture with a sibling <name>.actions.json also runs its actions);
//              stories:  every *.story.luau of the frozen project (every place);
//              compares: the `r-interface compare` replays frozen from out/compare (their options, Studio
//                clock R_INTERFACE_CLOCK, sibling order R_INTERFACE_ORDER, player, camera, place id, snapshots);
//              live:     live sessions over the stdio protocol (fixtures x 60 Hz / 120 / 144 Hz display
//                cadence x the default hover / scroll script, tools/engine/live/click.events.json,
//                --no-input, the input probe and presentation mode): every reply (timings aside), the
//                full scene after every frame (digest; the last one whole) and the verbose output.
//              Default: fixtures,live (a few minutes); --all: every corpus.
//   --fast     the npm test subset (corpus "fast"): edit-mode fixtures and probes mounted alone (no
//              project, so no frozen copy needed) plus three live runs
//   --no-batch runs every entry in a process of its own. By default entries run in a batch runner,
//              `r-interface engine-batch --threads <jobs>`: one process runs the entries side by side on
//              a thread per job slot, each exactly as a process of its own would (an engine and a VM of
//              its own, freed after it; its R_INTERFACE_* environment), and holds once what they all read (the
//              reflection database, module sources and bytecode, the project's listings, fonts). The
//              R_INTERFACE_* variables only a process environment can give (the wall clock's start, R_INTERFACE_EPOCH)
//              decide which runner an entry goes to, one per set of them: the entries of every corpus
//              have the same set, so one runner runs them all. An entry that fails runs again in a
//              process of its own, so its message is the one that process prints; one past --timeout is
//              stopped by the runner (the others go on), and a runner that cannot stop it is killed and
//              its other entries run again.
//   --no-threads  the batch workers of before: an `r-interface engine-batch` process per job slot, each
//              running entry after entry (also what an engine built before --threads gets)
//   --check-digests  checks the engine's digests of its scenes against this script's: a threaded runner
//              answers a scene entry with the digest of its normalized scene (native/src/engine/golden.rs:
//              this script's normalization and JSON.stringify, byte for byte, made where the scene is),
//              keeps the scene, and sends it only when this script finds the digest is not the recorded
//              one. A live entry's scenes come the same way: the digest of the scene after every frame,
//              and the last scene whole; a session that is not the recorded one by them runs again with
//              its scenes sent. With this flag every scene is sent too and both digests are made; one
//              that differs fails the run.
//   --rerun    runs every entry: without it, an entry that an earlier check found identical is not run
//              again while nothing it reads changed (the engine binary, the entry and its files, the
//              frozen inputs, data/, fixtures/, this script; out/golden/verified.json)
//   --write    records the selected entries (out/golden/<corpus>/<name>.json.gz and their digests in
//              tools/engine/golden.json) instead of checking them
//   --freeze   (normally with --write) copies the project (R_INTERFACE_PROJECT: its r-interface.json, the roots of its
//              places, cli/places.mjs, and external/*/src) and the compare replays into out/golden
//              first. Stories and compares (and the fixtures / live runs, which mount the default
//              place's roots beside them)
//              always run against that frozen copy, so project edits never show up as engine
//              regressions; without it only --fast runs. It also freezes the fonts (--freeze-fonts).
//   --freeze-fonts [<Studio version dir>]   copies the font files the engine reads into out/golden/fonts:
//              the Studio install's content/fonts and BuilderIcons package (default: the newest
//              install) and the cloud fonts and family files of the asset cache (<repo>/.cache/assets).
//              Every corpus then reads them (R_INTERFACE_FONT_ROOT) instead of the install and the cache, so a
//              Studio update (BuilderIcons gains glyphs about monthly, renumbering the rest) or a
//              cleared cache never shows up as an engine regression. The text corpus test
//              (native/tests/text_corpus.rs) reads the same set. A freeze is right when every corpus
//              and the text corpus stay identical with it.
//
// Cloud fonts: a machine's asset cache holds only the faces its renders drew, and a face it lacks is
// replaced by a substitute. So a run that differs from its golden (or is being recorded) and reports cloud
// fonts missing gets them as a render does (native/src/story_render.rs), in the cache and in the frozen set
// if there is one, and runs again; what cannot be fetched is named in the verdict.
//
// A check compares each entry's normalized output digest with tools/engine/golden.json (tracked);
// when out/golden holds the recorded output, a mismatch is explained field by field (status,
// script output, structure, properties, geometry, draw lists, diagnostics; for live runs the first
// differing reply). Normalization: timings removed, the repository / frozen project paths as <repo>
// / <project>, the Studio install as <studio-content>/ (its content folder) and <studio>/ (the rest of
// its version folder), the frozen fonts as the files they froze, printed table / function addresses as
// 0x?, a scene's editable-image files by their order (their names carry the process id). Every run starts its wall clock at the same moment (R_INTERFACE_EPOCH), so dates and countdowns stories
// print are part of the output.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { isDefaultStateDir, sharedStatePath, stateDir } from "../../cli/paths.mjs";
import { resolveAll, studioContentRoots } from "../../cli/assets.mjs";

import { engineBaseArgs, ensureEngine } from "../../cli/engine.mjs";
import { placeOf, placeRoots, readPlaces } from "../../cli/places.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const GOLDEN = path.join(ROOT, "out", "golden");
const DEFAULT_MANIFEST = path.join(ROOT, "tools", "engine", "golden.json");
const SNAPSHOT_NAME = "default";

let INPUTS = GOLDEN;
let OUT = GOLDEN;
let RECORDED = GOLDEN;
let PROJECT = path.join(INPUTS, "project");
let SNAPSHOTS = path.join(INPUTS, "snapshots", SNAPSHOT_NAME);
let FONTS = path.join(INPUTS, "fonts");
let MANIFEST = DEFAULT_MANIFEST;
// The project --freeze copies: R_INTERFACE_PROJECT (there is no default)
const SOURCE_PROJECT = process.env.R_INTERFACE_PROJECT ? path.resolve(process.env.R_INTERFACE_PROJECT) : null;
// The place fixtures and live runs mount beside them: the frozen project's first
const DEFAULT_PLACE = undefined;

function parseArgs(argv) {
	const args = {};
	for (let index = 0; index < argv.length; index++) {
		const key = argv[index];
		if (!key.startsWith("--")) continue;
		const next = argv[index + 1];
		if (next === undefined || next.startsWith("--")) args[key.slice(2)] = true;
		else {
			args[key.slice(2)] = next;
			index++;
		}
	}
	return args;
}

// Freezing

function copyTree(from, to, counts) {
	let entries;
	try {
		entries = fs.readdirSync(from, { withFileTypes: true });
	} catch {
		counts.skipped++;
		return;
	}
	fs.mkdirSync(to, { recursive: true });
	for (const entry of entries) {
		const source = path.join(from, entry.name), target = path.join(to, entry.name);
		try {
			if (entry.isDirectory()) copyTree(source, target, counts);
			else if (entry.isFile()) {
				fs.copyFileSync(source, target);
				counts.files++;
			}
		} catch {
			// names Windows cannot address (a directory "X."): the engine's scan skips them too
			counts.skipped++;
		}
	}
}

function gitState(dir) {
	const head = spawnSync("git", ["log", "-1", "--format=%H %cI"], { cwd: dir, encoding: "utf8", windowsHide: true });
	const status = spawnSync("git", ["status", "--porcelain"], { cwd: dir, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
	return { head: head.stdout.trim() || null, dirty: status.stdout ? status.stdout.split("\n").filter(Boolean).length : 0 };
}

function freeze(studio) {
	if (!SOURCE_PROJECT) throw new Error("--freeze copies R_INTERFACE_PROJECT: set it to the project to freeze");
	const started = Date.now();
	fs.rmSync(PROJECT, { recursive: true, force: true });
	const counts = { files: 0, skipped: 0 };
	for (const name of ["r-interface.json"]) {
		if (fs.existsSync(path.join(SOURCE_PROJECT, name))) {
			fs.mkdirSync(PROJECT, { recursive: true });
			fs.copyFileSync(path.join(SOURCE_PROJECT, name), path.join(PROJECT, name));
		}
	}
	// Every place's roots inside the project, once
	const rootDirs = [...new Set(readPlaces(SOURCE_PROJECT).flatMap(place => place.roots).map(root => path.relative(SOURCE_PROJECT, root)))];
	for (const dir of rootDirs.filter(dir => dir && !dir.startsWith("..") && !path.isAbsolute(dir))) {
		copyTree(path.join(SOURCE_PROJECT, dir), path.join(PROJECT, dir), counts);
	}
	const external = path.join(SOURCE_PROJECT, "external");
	for (const name of fs.existsSync(external) ? fs.readdirSync(external) : []) {
		if (fs.existsSync(path.join(external, name, "src"))) copyTree(path.join(external, name, "src"), path.join(PROJECT, "external", name, "src"), counts);
	}
	fs.rmSync(path.dirname(SNAPSHOTS), { recursive: true, force: true });

	// Compare replays: options, recorded clock, order dump and sources outside fixtures/ and the project
	const compares = [];
	const replays = path.join(INPUTS, "compares-input");
	fs.rmSync(replays, { recursive: true, force: true });
	const root = path.join(ROOT, "out", "compare");
	for (const name of fs.existsSync(root) ? fs.readdirSync(root).sort() : []) {
		const reportPath = path.join(root, name, "report.json");
		if (!fs.existsSync(reportPath)) continue;
		const report = JSON.parse(fs.readFileSync(reportPath, "utf8"));
		const o = report.options;
		if (!o || !report.source) continue;
		let file = path.resolve(ROOT, report.source);
		if (!fs.existsSync(file)) continue;
		const dir = path.join(replays, name);
		fs.mkdirSync(dir, { recursive: true });
		const inProject = path.relative(SOURCE_PROJECT, file);
		if (!inProject.startsWith("..") && !path.isAbsolute(inProject)) file = { project: inProject.split(path.sep).join("/") };
		else if (!path.relative(path.join(ROOT, "fixtures"), file).startsWith("..")) file = { repo: path.relative(ROOT, file).split(path.sep).join("/") };
		else {
			fs.copyFileSync(file, path.join(dir, path.basename(file)));
			file = { replay: path.basename(file) };
		}
		const copy = (value, as) => {
			if (!value || !fs.existsSync(value)) return null;
			fs.copyFileSync(value, path.join(dir, as));
			return as;
		};
		const normalized = (file.project || "").toLowerCase();
		compares.push({
			name: `compare-${name}`,
			file,
			place: o.place || (file.project ? placeOf(SOURCE_PROJECT, path.join(SOURCE_PROJECT, file.project)) : readPlaces(SOURCE_PROJECT)[0].name),
			options: {
				viewport: String(o.viewport), scale: String(o.scale), time: String(o.time),
				...(o.camera ? { camera: String(o.camera) } : {}),
				...(o.placeId !== undefined && o.placeId !== null ? { "place-id": String(o.placeId) } : {}),
				...(Array.isArray(o.background) ? { background: o.background.join(",") } : {}),
				...(o.rotationClipping ? { "rotation-clipping": String(o.rotationClipping) } : {}),
				...(o.controls ? { controls: String(o.controls) } : {}),
			},
			clock: copy(o.clock, "clock.json"),
			order: copy(o.order, "order.json"),
			player: o.player ?? null,
			snapshots: false, // a compare's Studio snapshots are not frozen
		});
	}
	fs.writeFileSync(path.join(INPUTS, "compares.json"), JSON.stringify(compares, null, 1));
	const state = { frozen: new Date().toISOString(), project: SOURCE_PROJECT, git: gitState(SOURCE_PROJECT), files: counts.files, skipped: counts.skipped, compares: compares.length };
	fs.writeFileSync(path.join(INPUTS, "frozen.json"), JSON.stringify(state, null, 1));
	console.log(`frozen ${counts.files} files (${counts.skipped} unreadable names skipped) and ${compares.length} compare replays in ${((Date.now() - started) / 1000).toFixed(0)} s -> ${path.relative(ROOT, INPUTS)}`);
	freezeFonts(studio);
}

// The files the engine's font registry indexes (native/src/engine/text/fonts.rs preload): font files and
// family JSONs; the cache's fonts.json is its download index
const FONT_FILE = name => /\.(ttf|otf|ttc|json)$/i.test(name) && name !== "fonts.json";
const BUILDER_ICONS = path.join("ExtraContent", "LuaPackages", "Packages", "_Index", "BuilderIcons");

// out/golden/fonts: studio/ laid out like the install, assets/ like the cache, manifest.json (sources and
// SHA-256 of every file). Written beside it and renamed over it, so a failed copy leaves the old set.
function freezeFonts(studio) {
	const version = studio ? path.resolve(studio) : studioContentRoots()[0];
	if (!version || !fs.existsSync(path.join(version, "content", "fonts"))) {
		throw new Error(`--freeze-fonts: ${version ? `${version} has no content/fonts` : "no Studio install found"} (pass a …/Roblox/Versions/version-<hash> directory)`);
	}
	const cache = path.join(stateDir(), "assets");
	const target = `${FONTS}.${process.pid}.tmp`;
	fs.rmSync(target, { recursive: true, force: true });
	const files = {};
	const copy = (from, relative) => {
		const to = path.join(target, relative);
		fs.mkdirSync(path.dirname(to), { recursive: true });
		fs.copyFileSync(from, to);
		files[relative.split(path.sep).join("/")] = createHash("sha256").update(fs.readFileSync(to)).digest("hex");
	};
	const walk = (dir, relative) => {
		for (const entry of fs.existsSync(dir) ? fs.readdirSync(dir, { withFileTypes: true }) : []) {
			if (entry.isDirectory()) walk(path.join(dir, entry.name), path.join(relative, entry.name));
			else if (entry.isFile() && FONT_FILE(entry.name)) copy(path.join(dir, entry.name), path.join(relative, entry.name));
		}
	};
	walk(path.join(version, "content", "fonts"), path.join("studio", "content", "fonts"));
	walk(path.join(version, BUILDER_ICONS), path.join("studio", BUILDER_ICONS));
	for (const entry of fs.existsSync(cache) ? fs.readdirSync(cache, { withFileTypes: true }) : []) {
		if (entry.isFile() && FONT_FILE(entry.name)) copy(path.join(cache, entry.name), path.join("assets", entry.name));
	}
	const manifest = { frozen: new Date().toISOString(), studio: version, cache, files };
	fs.writeFileSync(path.join(target, "manifest.json"), JSON.stringify(manifest, null, 1));
	fs.rmSync(FONTS, { recursive: true, force: true });
	fs.renameSync(target, FONTS);
	FROZEN_FONTS = manifest;
	const count = prefix => Object.keys(files).filter(name => name.startsWith(prefix)).length;
	console.log(`froze ${count("studio/")} Studio font files (${version}) and ${count("assets/")} cached cloud font files -> ${path.relative(ROOT, FONTS)}`);
}

function frozenFonts() {
	try {
		return JSON.parse(fs.readFileSync(path.join(FONTS, "manifest.json"), "utf8"));
	} catch {
		return null;
	}
}

// A cloud font the frozen set did not get (the cache lacked it when it was frozen). Never mutates an external
// read-only --inputs folder.
function addFrozenFont(file) {
	if (INPUTS !== OUT) return;
	const relative = path.posix.join("assets", path.basename(file));
	const temporary = path.join(FONTS, `${relative}.${process.pid}.tmp`);
	fs.mkdirSync(path.dirname(temporary), { recursive: true });
	fs.copyFileSync(file, temporary);
	fs.renameSync(temporary, path.join(FONTS, relative));
	FROZEN_FONTS.files[relative] = fileDigest(file);
	writeJson(path.join(FONTS, "manifest.json"), FROZEN_FONTS);
}

const fontFailures = new Map();
const fetchedFonts = new Map();
let fontFetches = Promise.resolve();

// One download at a time: job slots ask for the same fonts (`r-interface assets fetch --fonts`, the engine's
// downloader). Whether any arrived.
function fetchFonts(ids) {
	fontFetches = fontFetches.then(async () => {
		let arrived = false;
		let results;
		try {
			results = await resolveAll(ids.map(String), { fonts: true, engine: ENGINE });
		} catch (error) {
			for (const id of ids) fontFailures.set(String(id), error.message);
			return false;
		}
		for (const id of ids) {
			const key = String(id);
			const { kind, file, error } = results.get(key) ?? { error: "unresolved" };
			if (error || (kind !== "font" && kind !== "json")) {
				fontFailures.set(key, error || `asset ${id} is a ${kind}, not a font`);
				continue;
			}
			if (FROZEN_FONTS && !FROZEN_FONTS.files[path.posix.join("assets", path.basename(file))]) addFrozenFont(file);
			fontFailures.delete(key);
			fetchedFonts.set(key, file);
			arrived = true;
		}
		return arrived;
	});
	return fontFetches;
}

const missingFonts = now => asArray(now.missingFontAssets ?? (now.scene ?? now.lastScene)?.diagnostics?.missingFontAssets);

// A live run's record (LIVE_MISMATCH) when it tells more than that the session is not the recorded one: the engine's
// digests of the session were not this script's (a first pass that was not the recorded one where the full scenes
// are, a last scene the two digest differently, two passes of one session that are not the same), or the pass that
// would tell did not run. None for a record whose two passes made one digest (`agreed`): the engine and this script
// say the same of that session, as they do of a scene that differs.
const liveDisagreement = now => {
	const record = now && typeof now === "object" ? LIVE_MISMATCH.get(now) ?? null : null;
	return record && record.agreed !== true ? record : null;
};

// A family's JSON arrives first, then its faces. A check's run with the fonts is a check like the first: where the
// runner digests, it answers with its digests again (`expected`), so they are compared on the run that decides.
// A run that only lacked its fonts recovers so: its first pass was not the recorded one by the engine's digests and
// by this script's alike (a cold font cache, where the frozen set lacks a face), and the run with the fonts is the
// entry's verdict. A live session whose digests disagreed (`liveDisagreement`) stays so through these runs: the run
// with the fonts is another object, so the record goes with it, and a run that then matches is that record's
// diagnostic, never the entry's verdict.
async function withCloudFonts(entry, first, worker, expected = null, hooks = {}) {
	const fetch = hooks.fetchFonts ?? fetchFonts;
	const again = hooks.rerun ?? (() => (entry.live ? runLive(entry, worker, expected) : runScene(entry, worker, expected)));
	let carried = liveDisagreement(first), holder = first;
	let now = first;
	for (let round = 0; round < 3; round++) {
		const missing = missingFonts(now);
		if (!missing.length || !(await fetch(missing))) break;
		now = await again();
		// (a run with the fonts whose own digests disagree is held to it from then on, like a first run's)
		if (!carried && (carried = liveDisagreement(now))) holder = now;
	}
	if (carried && now !== holder && now && typeof now === "object") {
		const own = LIVE_MISMATCH.get(now);
		LIVE_MISMATCH.set(now, {
			...carried,
			...(own ?? {}),
			firstDigest: carried.firstDigest,
			disagreed: carried.disagreed || own?.disagreed === true,
			agreed: false,
			rerunMatched: own ? own.rerunMatched : expected !== null && digestOf(now) === expected,
			afterCloudFonts: true,
			diagnostic: now,
		});
	}
	return now;
}

// One entry's run and what it comes to: `identical` only for a run whose digest is the recorded one and whose
// first live pass (if it had one) was too
async function runEntry(entry, worker, recorded, write = false, hooks = {}) {
	const first = hooks.run ?? (() => (entry.live ? runLive(entry, worker, recorded) : runScene(entry, worker, recorded)));
	let now = await first();
	let value = write ? null : digestOf(now);
	if (write || value !== recorded) {
		const retried = await withCloudFonts(entry, now, worker, write ? null : recorded, hooks);
		if (retried !== now) {
			now = retried;
			value = null;
		}
	}
	if (value === null) value = digestOf(now);
	const liveMismatch = write ? null : LIVE_MISMATCH.get(now) ?? null;
	return { now, value, liveMismatch, identical: !write && typeof recorded === "string" && value === recorded && !liveMismatch };
}

// Entries

const projectRoots = place => placeRoots(PROJECT, place).filter(dir => fs.existsSync(dir));
const snapshotsFor = () => null;
const frozen = () => fs.existsSync(path.join(INPUTS, "frozen.json")) && fs.existsSync(PROJECT);

function listStories(place) {
	const files = [];
	const walk = dir => {
		for (const item of fs.readdirSync(dir, { withFileTypes: true })) {
			const full = path.join(dir, item.name);
			if (item.isDirectory()) walk(full);
			else if (item.name.endsWith(".story.luau")) files.push(full);
		}
	};
	// A story under a root that several places mount belongs to the first of them
	const places = readPlaces(PROJECT);
	const earlier = places.slice(0, places.findIndex(item => item.name === place)).flatMap(item => item.roots);
	for (const dir of placeRoots(PROJECT, place).filter(root => !earlier.includes(root))) {
		if (fs.existsSync(dir)) walk(dir);
	}
	return files.sort();
}

// Fixtures mount beside the frozen project's default place, as `r-interface render` mounts them; the fast subset
// (corpus "fast") mounts them alone, so it needs no frozen project
// The text fixtures: the ones also recorded in the quarter-pixel text mode (R_INTERFACE_TEXT_SUBPIXEL=on, docs/text.md
// "Text modes"), as `edit/<name>@quarter`, so the mode that is not the default keeps its goldens too
const TEXT_FIXTURE = /^(text-|layout-(richscaled|text|truncate)|stroke-text-)/;

function fixtureEntries(fast) {
	const entries = [];
	const files = [
		...fs.readdirSync(path.join(ROOT, "fixtures")).filter(name => name.endsWith(".luau")).sort().map(name => [name, path.join(ROOT, "fixtures", name)]),
		// created-trace.luau is a standalone script, not a fixture
		...fs.readdirSync(path.join(ROOT, "tools", "engine", "probes")).filter(name => name.endsWith(".luau") && name !== "created-trace.luau").sort()
			.map(name => [`probe-${name}`, path.join(ROOT, "tools", "engine", "probes", name)]),
	];
	for (const mode of fast ? ["edit"] : ["edit", "play"]) {
		for (const [name, file] of files) {
			const base = { corpus: fast ? "fast" : "fixtures", kind: "fixture", file, roots: fast ? [path.join(ROOT, "fixtures")] : projectRoots(DEFAULT_PLACE),
				snapshots: fast ? null : snapshotsFor(DEFAULT_PLACE), options: { viewport: "1200x900", scale: "1.5", time: "1", mode }, env: {} };
			const stem = name.replace(/\.luau$/, "");
			entries.push({ ...base, name: `${mode}/${stem}` });
			const actions = file.replace(/\.luau$/, ".actions.json");
			if (fs.existsSync(actions)) entries.push({ ...base, name: `${mode}/${stem}+actions`, options: { ...base.options, actions } });
			if (mode === "edit" && TEXT_FIXTURE.test(stem)) entries.push({ ...base, name: `${mode}/${stem}@quarter`, env: { R_INTERFACE_TEXT_SUBPIXEL: "on" } });
		}
	}
	return entries;
}

function storyEntries() {
	const entries = [];
	for (const place of readPlaces(PROJECT).map(item => item.name)) {
		for (const file of listStories(place)) {
			const relative = path.relative(PROJECT, file).split(path.sep).join("/").replace(/\.story\.luau$/, "");
			entries.push({ corpus: "stories", name: relative, kind: "story", file, roots: projectRoots(place), snapshots: snapshotsFor(place),
				options: { viewport: "1200x900", scale: "1.5", time: "1" }, env: {} });
		}
	}
	return entries;
}

function compareEntries() {
	const list = JSON.parse(fs.readFileSync(path.join(INPUTS, "compares.json"), "utf8"));
	return list.map(item => {
		const dir = path.join(INPUTS, "compares-input", item.name.replace(/^compare-/, ""));
		const file = item.file.project ? path.join(PROJECT, item.file.project) : item.file.repo ? path.join(ROOT, item.file.repo) : path.join(dir, item.file.replay);
		const options = { ...item.options };
		if (options.controls && !options.controls.trim().startsWith("{")) options.controls = path.resolve(ROOT, options.controls);
		return {
			corpus: "compares", name: item.name, kind: file.endsWith(".story.luau") ? "story" : "fixture", file, roots: projectRoots(item.place),
			snapshots: item.snapshots ? SNAPSHOTS : null, options,
			env: {
				R_INTERFACE_CLOCK: item.clock ? path.join(dir, item.clock) : null,
				R_INTERFACE_ORDER: item.order ? path.join(dir, item.order) : null,
				R_INTERFACE_PLAYER: item.player?.name ?? null,
				R_INTERFACE_PLAYER_ID: item.player?.id !== undefined && item.player?.id !== null ? String(item.player.id) : null,
				R_INTERFACE_PLAYER_DISPLAY: item.player?.display ?? null,
			},
		};
	});
}

function readEvents(file) {
	return JSON.parse(fs.readFileSync(path.join(ROOT, file), "utf8"));
}

function liveEntries(fast) {
	const click = "tools/engine/live/click.events.json";
	const probeEvents = "tools/engine/probes/input.events.json";
	const cadences = [["60hz", null, 1 / 60], ["120hz", "display", 0.008333333333], ["144hz", "display", 0.006944444444]];
	const entries = [];
	const add = (file, label, options = {}) => {
		const kind = file.endsWith(".story.luau") ? "story" : "fixture";
		const inProject = !path.relative(PROJECT, file).startsWith("..");
		const place = inProject ? placeOf(PROJECT, file) : DEFAULT_PLACE;
		entries.push({ live: true, corpus: fast ? "fast" : "live", name: `${fast ? "live/" : ""}${path.basename(file).replace(/\.(story\.)?luau$/, "")}/${label}`, kind, file,
			roots: fast ? [path.join(ROOT, "fixtures")] : projectRoots(place), snapshots: fast ? null : snapshotsFor(place),
			options: { viewport: "1200x900", scale: "1.5", time: "0" }, env: {}, frames: 90, dt: 1 / 60, cadence: null, events: null, ...options });
	};
	const fixture = name => path.join(ROOT, "fixtures", name);
	if (fast) {
		add(fixture("live-scroll.luau"), "60hz-default");
		add(fixture("interaction-textbox.luau"), "120hz-click", { cadence: "display", dt: 0.008333333333, events: readEvents(click) });
		add(path.join(ROOT, "tools", "engine", "probes", "input.luau"), "60hz-input-probe", { events: readEvents(probeEvents), frames: 120 });
		return entries;
	}
	const sources = ["live-scroll.luau", "live-rotated-cull.luau", "live-stress.luau", "stories-autosize-cull.luau",
		"interaction-scroll.luau", "interaction-textbox.luau", "interaction-autobuttoncolor.luau"].map(fixture);
	for (const file of sources) {
		for (const [label, cadence, dt] of cadences) {
			add(file, `${label}-default`, { cadence, dt });
			add(file, `${label}-click`, { cadence, dt, events: readEvents(click) });
		}
		add(file, "60hz-no-input", { noInput: true });
	}
	for (const [label, cadence, dt] of cadences) {
		add(path.join(ROOT, "tools", "engine", "probes", "input.luau"), `${label}-input-probe`, { cadence, dt, events: readEvents(probeEvents), frames: 120 });
	}
	for (const file of ["live-scroll.luau", "live-rotated-cull.luau", "stories-autosize-cull.luau", "live-stress.luau"].map(fixture)) {
		add(file, "60hz-presentation", { presentation: true });
		add(file, "144hz-presentation", { presentation: true, cadence: "display", dt: 0.006944444444 });
	}
	return entries;
}

// Running the engine

let TIMEOUT = 180;
// The wall clock every run starts at (R_INTERFACE_EPOCH, Unix seconds: 2026-09-26 22:40 UTC)
const EPOCH = "1790460000";
let ENGINE = null;

function run(argv, { env, input } = {}) {
	return new Promise(resolve => {
		const child = spawn(ENGINE, argv, { cwd: ROOT, env, windowsHide: true });
		const out = [], err = [];
		let timedOut = false;
		const timer = setTimeout(() => {
			timedOut = true;
			spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
			child.kill();
		}, TIMEOUT * 1000);
		child.stdout.on("data", chunk => out.push(chunk));
		child.stderr.on("data", chunk => err.push(chunk));
		child.on("error", error => resolve({ status: -1, stdout: "", stderr: String(error) }));
		child.on("close", status => {
			clearTimeout(timer);
			resolve({ status, timedOut, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8") });
		});
		child.stdin.on("error", () => {});
		child.stdin.end(input ?? "");
	});
}

// Batch workers (--no-batch turns them off): `r-interface engine-batch` reads one job a line,
// {argv, env, inline?, commands?}, streams inline scene / live reply lines, and answers each
// with a line starting BATCH_ANSWER (engine/cli.rs batch)
const BATCH_ANSWER = "@@R-INTERFACE-BATCH ";
const BATCH_SCENE = "@@R-INTERFACE-SCENE ";
let BATCH = true;

// R_INTERFACE_* variables that belong to the caller's environment (engine binary and state/cache directory),
// preserved across entry runs so downloaded cloud fonts land in the same state dir the engine reads
const KEEP_R_INTERFACE_ENV = new Set(["R_INTERFACE_BIN", "R_INTERFACE_STATE_DIR", "R_INTERFACE_CACHE_DIR"]);
const BASE_ENV = {};
const BASE_R_INTERFACE_ENV = {};
for (const [key, value] of Object.entries(process.env)) {
	if (!key.startsWith("R_INTERFACE_") || KEEP_R_INTERFACE_ENV.has(key)) BASE_ENV[key] = value;
	if (KEEP_R_INTERFACE_ENV.has(key) && key !== "R_INTERFACE_BIN") BASE_R_INTERFACE_ENV[key] = value;
}

function killChildTree(child) {
	if (!child) return;
	if (process.platform === "win32" && child.pid) {
		spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
	}
	try {
		child.kill("SIGKILL");
	} catch {}
}

function parseBatchSceneLine(line, expectedId) {
	const body = line.slice(BATCH_SCENE.length);
	if (expectedId !== null && expectedId !== undefined) {
		const space = body.indexOf(" ");
		if (space > 0) {
			const idText = body.slice(0, space);
			if (/^\d+$/.test(idText)) {
				if (Number(idText) !== expectedId) return { mismatch: true, json: null };
				return { mismatch: false, json: body.slice(space + 1) };
			}
		}
		return { mismatch: true, json: null };
	}
	return { mismatch: false, json: body };
}

const MAX_WORKER_STDERR = 8192;
function appendBoundedStderr(current, chunk, limit = MAX_WORKER_STDERR) {
	const next = current + String(chunk);
	return next.length > limit ? next.slice(next.length - limit) : next;
}

// Ends a runner by closing its stdin, and answers how it ended: null when it left with code 0, else what it left
// with ({ code, signal }, `timedOut` when it had to be killed, `error` when it could not be waited for), which the
// caller reports (a runner that fails as it flushes its store has not done its work)
function endChild(child, timeoutMs) {
	const status = (code, signal, more = {}) => (code === 0 && !signal && !more.timedOut && !more.error ? null : { code: code ?? null, signal: signal ?? null, ...more });
	return new Promise(resolve => {
		if (child.exitCode !== null || child.signalCode !== null) {
			resolve(status(child.exitCode, child.signalCode));
			return;
		}
		let finished = false, timedOut = false;
		const done = (code, signal, more = {}) => {
			if (finished) return;
			finished = true;
			clearTimeout(timer);
			resolve(status(code, signal, timedOut ? { ...more, timedOut: true } : more));
		};
		const timer = setTimeout(() => {
			timedOut = true;
			killChildTree(child);
			done(child.exitCode, child.signalCode);
		}, timeoutMs);
		child.once("close", (code, signal) => done(code, signal));
		child.once("error", error => done(child.exitCode, child.signalCode, { error: error?.message ?? String(error) }));
		try {
			child.stdin.end();
		} catch {}
	});
}
const describeEnd = end => [end.timedOut ? "killed after ignoring the end of its input" : null, end.error, end.signal ? `signal ${end.signal}` : null, end.code !== null && end.code !== 0 ? `exit ${end.code}` : null].filter(Boolean).join(", ") || "unknown status";

class BatchWorker {
	constructor({ spawnCommand = null, timeoutMs = null } = {}) {
		this.child = null;
		this.waiting = null;
		this.onLine = null;
		this.nextId = 0;
		this.currentId = null;
		this.spawnCommand = spawnCommand;
		this.timeoutMs = timeoutMs;
		this.lastStderr = "";
	}

	start() {
		const child = this.spawnCommand
			? this.spawnCommand()
			: spawn(ENGINE, ["engine-batch", "--frozen"], { cwd: ROOT, env: BASE_ENV, windowsHide: true });
		this.child = child;
		this.lastStderr = "";
		let pending = "";
		child.stdout.setEncoding("utf8");
		child.stdout.on("data", chunk => {
			if (this.child !== child) return;
			let start = 0;
			let newline = chunk.indexOf("\n");
			if (newline < 0) {
				pending += chunk;
				return;
			}
			while (newline >= 0) {
				if (this.child !== child) return;
				const raw = start === 0 && pending ? pending + chunk.slice(0, newline) : chunk.slice(start, newline);
				pending = "";
				const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
				if (line.startsWith(BATCH_ANSWER)) {
					let parsed;
					try {
						parsed = JSON.parse(line.slice(BATCH_ANSWER.length));
					} catch {
						const waiting = this.waiting;
						this.stop();
						if (waiting) waiting(null);
						return;
					}
					if (this.currentId !== null && parsed.id !== this.currentId) {
						const waiting = this.waiting;
						this.stop();
						if (waiting) waiting(null);
						return;
					}
					if (parsed && parsed.code !== 0 && !parsed.stderr && this.lastStderr) {
						parsed.workerStderr = this.lastStderr;
					}
					this.answer(parsed);
				} else if (line.startsWith(BATCH_SCENE)) {
					const parsed = parseBatchSceneLine(line, this.currentId);
					if (parsed.mismatch) {
						const waiting = this.waiting;
						this.stop();
						if (waiting) waiting(null);
						return;
					}
					if (this.onLine) this.onLine(BATCH_SCENE + parsed.json);
				} else if (this.onLine) {
					this.onLine(line);
				}
				start = newline + 1;
				newline = chunk.indexOf("\n", start);
			}
			if (start < chunk.length) pending = chunk.slice(start);
		});
		child.stderr.setEncoding("utf8");
		child.stderr.on("data", chunk => {
			if (this.child !== child) return;
			this.lastStderr = appendBoundedStderr(this.lastStderr, chunk);
		});
		child.stdin.on("error", () => {});
		child.on("error", () => {});
		child.on("close", () => {
			// Ignore close events from a stale child that was already stopped/replaced after a timeout.
			if (this.child !== child) return;
			this.child = null;
			if (this.waiting && this.lastStderr.trim()) {
				console.error(`[batch-worker stderr]\n${this.lastStderr.trim()}`);
			}
			this.answer(null);
		});
	}

	answer(value) {
		const waiting = this.waiting;
		this.waiting = null;
		this.onLine = null;
		this.currentId = null;
		if (waiting) waiting(value);
	}

	// The run's answer ({code, error, stderr?}), "timeout", or null when the worker is gone
	run(argv, env, { inline = false, commands = null, dedupScenes = false, onLine = null } = {}) {
		if (!this.child) this.start();
		const child = this.child;
		const id = ++this.nextId;
		return new Promise(resolve => {
			const limitMs = this.timeoutMs ?? TIMEOUT * 1000;
			const timer = setTimeout(() => {
				this.stop();
				resolve("timeout");
			}, limitMs);
			this.currentId = id;
			this.onLine = onLine;
			this.waiting = value => {
				clearTimeout(timer);
				resolve(value);
			};
			const payload = { id, argv, env };
			if (inline) payload.inline = true;
			if (commands) payload.commands = commands;
			if (dedupScenes) payload.dedupScenes = true;
			child.stdin.write(JSON.stringify(payload) + "\n");
		});
	}

	stop() {
		const child = this.child;
		this.child = null;
		this.waiting = null;
		this.onLine = null;
		this.currentId = null;
		if (!child) return;
		try {
			child.stdin.end();
		} catch {}
		killChildTree(child);
	}

	close(timeoutMs = 10_000) {
		const child = this.child;
		this.child = null;
		this.waiting = null;
		this.onLine = null;
		this.currentId = null;
		if (!child) return Promise.resolve(null);
		return endChild(child, timeoutMs);
	}
}

// Session reply lines of a threaded runner's job start with this and the job's id (engine/batch.rs)
const SESSION_TAG = "@@R-INTERFACE#";
// A runner past an entry's time limit stops the entry itself; one that has not answered this long after it is killed
const KILL_AFTER_LIMIT_MS = 30_000;
// This process's environment without its R_INTERFACE_* variables: a threaded runner starts with these and the variables
// its entries need a process to have (poolFor)
const PLAIN_ENV = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("R_INTERFACE_")));

// A threaded batch runner (`r-interface engine-batch --frozen --threads N`, engine/batch.rs): one process that runs
// the jobs it is sent side by side, every line of its output naming its job. `variables`: the R_INTERFACE_* variables it
// starts with, which its jobs must name too.
class BatchPool {
	// (spawnCommand, timeoutMs, graceMs: a test's stand-in runner and its limits)
	constructor(variables, threads, { spawnCommand = null, timeoutMs = null, graceMs = KILL_AFTER_LIMIT_MS } = {}) {
		this.variables = variables;
		this.threads = threads;
		this.child = null;
		this.jobs = new Map();
		this.nextId = 0;
		this.spawnCommand = spawnCommand;
		this.timeoutMs = timeoutMs;
		this.graceMs = graceMs;
		this.lastStderr = "";
	}

	start() {
		const child = this.spawnCommand
			? this.spawnCommand()
			: spawn(ENGINE, ["engine-batch", "--frozen", "--threads", String(this.threads)], { cwd: ROOT, env: { ...PLAIN_ENV, ...this.variables }, windowsHide: true });
		this.child = child;
		this.lastStderr = "";
		let pending = "";
		child.stdout.setEncoding("utf8");
		child.stdout.on("data", chunk => {
			if (this.child !== child) return;
			let start = 0;
			let newline = chunk.indexOf("\n");
			if (newline < 0) {
				pending += chunk;
				return;
			}
			while (newline >= 0) {
				if (this.child !== child) return;
				const raw = start === 0 && pending ? pending + chunk.slice(0, newline) : chunk.slice(start, newline);
				pending = "";
				this.line(raw.endsWith("\r") ? raw.slice(0, -1) : raw);
				start = newline + 1;
				newline = chunk.indexOf("\n", start);
			}
			if (start < chunk.length) pending = chunk.slice(start);
		});
		child.stderr.setEncoding("utf8");
		child.stderr.on("data", chunk => {
			if (this.child !== child) return;
			this.lastStderr = appendBoundedStderr(this.lastStderr, chunk);
		});
		child.stdin.on("error", () => {});
		child.on("error", () => {});
		child.on("close", () => {
			// (a runner already stopped or replaced: its jobs were answered then)
			if (this.child !== child) return;
			this.child = null;
			if (this.jobs.size > 0 && this.lastStderr.trim()) {
				console.error(`[batch-pool stderr]\n${this.lastStderr.trim()}`);
			}
			this.fail();
		});
	}

	// A line's job and the rest of the line, for the lines that start `<prefix><id> `
	tagged(line, prefix) {
		const space = line.indexOf(" ", prefix.length);
		const id = space > 0 ? line.slice(prefix.length, space) : "";
		return /^\d+$/.test(id) ? [this.jobs.get(Number(id)), line.slice(space + 1)] : [undefined, ""];
	}

	line(line) {
		if (line.startsWith(BATCH_ANSWER)) {
			let parsed;
			try {
				parsed = JSON.parse(line.slice(BATCH_ANSWER.length));
			} catch {
				// an answer that cannot be read leaves no way to tell whose it was
				this.stop();
				return;
			}
			const job = this.jobs.get(parsed.id);
			if (!job) return;
			this.jobs.delete(parsed.id);
			clearTimeout(job.timer);
			// A scene the runner keeps for this job (engine/batch.rs): released, or sent, once its digest is seen
			if (parsed.kept === true) {
				const child = this.child;
				const id = parsed.id;
				parsed.release = () => {
					if (this.child === child) child.stdin.write(`{"release":${id}}\n`);
				};
				parsed.scene = () => this.keptScene(id, child);
			}
			if (parsed.code !== 0 && !parsed.stderr && this.lastStderr) {
				parsed.workerStderr = this.lastStderr;
			}
			job.resolve(parsed.timeout === true ? "timeout" : parsed);
		} else if (line.startsWith(BATCH_SCENE)) {
			const [job, scene] = this.tagged(line, BATCH_SCENE);
			if (job?.onLine) job.onLine(BATCH_SCENE + scene);
		} else if (line.startsWith(SESSION_TAG)) {
			const [job, reply] = this.tagged(line, SESSION_TAG);
			if (job?.onLine) job.onLine(`@@R-INTERFACE ${reply}`);
		}
	}

	// The scene the runner kept for job `id`, as its inline scene line's text; null when it is not to be had
	keptScene(id, child) {
		if (this.child !== child) return Promise.resolve(null);
		return new Promise(resolve => {
			let scene = null;
			const done = answer => resolve(answer && answer !== "timeout" && answer.code === 0 ? scene : null);
			const timer = setTimeout(() => {
				if (this.jobs.delete(id)) done(null);
			}, 60_000);
			this.jobs.set(id, {
				resolve: done,
				timer,
				onLine(line) {
					if (line.startsWith(BATCH_SCENE)) scene = line.slice(BATCH_SCENE.length);
				},
			});
			child.stdin.write(`{"send":${id}}\n`);
		});
	}

	// Every job still waiting gets `value` (null: the runner is gone, so the entry runs in a process of its own)
	fail(value = null) {
		const jobs = [...this.jobs.values()];
		this.jobs.clear();
		for (const job of jobs) {
			clearTimeout(job.timer);
			job.resolve(value);
		}
	}

	// The run's answer ({code, error, stderr?, digest?}), "timeout", or null when the runner is gone
	run(argv, env, { inline = false, commands = null, dedupScenes = false, digest = null, onLine = null } = {}) {
		if (!this.child) this.start();
		const child = this.child;
		const id = ++this.nextId;
		return new Promise(resolve => {
			const limitMs = this.timeoutMs ?? TIMEOUT * 1000;
			// The runner stops a job at its limit and answers it; this is for a job it cannot stop (stuck outside Luau)
			const timer = setTimeout(() => {
				if (!this.jobs.delete(id)) return;
				resolve("timeout");
				if (this.child === child) this.stop();
			}, limitMs + this.graceMs);
			this.jobs.set(id, { resolve, onLine, timer });
			const payload = { id, argv, env, timeout: limitMs / 1000 };
			if (inline) payload.inline = true;
			if (commands) payload.commands = commands;
			if (dedupScenes) payload.dedupScenes = true;
			if (digest) payload.digest = digest;
			child.stdin.write(JSON.stringify(payload) + "\n");
		});
	}

	stop() {
		const child = this.child;
		this.child = null;
		this.fail();
		if (!child) return;
		try {
			child.stdin.end();
		} catch {}
		killChildTree(child);
	}

	// Lets the runner finish: its stdin ends, it flushes its module store and exits
	close(timeoutMs = 60_000) {
		const child = this.child;
		if (!child) return Promise.resolve(null);
		return endChild(child, timeoutMs);
	}
}

// What the engine's batch runner offers (`r-interface engine-batch --describe`): null for an engine from before
// threaded runners, which prints nothing and gets a batch worker per job slot
let RUNNER = null;
function describeRunner() {
	const result = spawnSync(ENGINE, ["engine-batch", "--describe"], { cwd: ROOT, env: PLAIN_ENV, encoding: "utf8", input: "", windowsHide: true, timeout: 60_000 });
	try {
		const described = JSON.parse(String(result.stdout).trim().split(/\r?\n/).pop());
		return described && described.threads === true && Array.isArray(described.jobScoped) && Array.isArray(described.given) ? described : null;
	} catch {
		return null;
	}
}

// The threaded runner an entry's jobs go to: the one started with the R_INTERFACE_* variables of the entry that only a
// process environment can give (the engine reads R_INTERFACE_EPOCH so; every entry has the same, so one runner runs every
// corpus); the variables the runner holds for each job (`jobScoped`, and `given`: a compare replay's clock and
// player) are the job's own
const POOLS = new Map();
function poolFor(env, threads, own = []) {
	const names = Object.keys(env).filter(name => own.includes(name) || (!RUNNER.jobScoped.includes(name) && !RUNNER.given.includes(name))).sort();
	const key = JSON.stringify(names.map(name => [name, env[name]]));
	let pool = POOLS.get(key);
	if (!pool) POOLS.set(key, (pool = new BatchPool(Object.fromEntries(names.map(name => [name, env[name]])), threads)));
	return pool;
}

// A job slot's worker over the threaded runners: each job goes to the runner that has its variables. A runner
// answers code 3 and the names for a job whose variables it cannot give on a thread after all (a player the
// engine refuses, engine/env.rs): that job goes to a runner started with them.
function pooledWorker(threads) {
	return {
		// (whether the runner answers a scene job with the digest of its scene: runScene; and a session job's
		// `scene` commands with the digests of its scenes: runLive)
		digests: RUNNER.digest === true,
		sessionDigests: RUNNER.sessionDigest === true,
		async run(argv, env, options) {
			const answer = await poolFor(env, threads).run(argv, env, options);
			const unmet = answer && answer !== "timeout" && answer.code === 3 && Array.isArray(answer.environment) ? answer.environment.filter(name => name in env) : [];
			return unmet.length ? poolFor(env, threads, unmet).run(argv, env, options) : answer;
		},
		close: () => Promise.resolve(null),
	};
}

// The R_INTERFACE_* part of an entry's environment (a batch job's)
function batchEnv(entry) {
	const env = { ...BASE_R_INTERFACE_ENV, R_INTERFACE_EPOCH: EPOCH };
	if (FROZEN_FONTS) env.R_INTERFACE_FONT_ROOT = FONTS;
	for (const [key, value] of Object.entries(entry.env)) {
		if (value !== null && value !== undefined && key.startsWith("R_INTERFACE_") && key !== "R_INTERFACE_BIN") env[key] = value;
	}
	return env;
}

// Environment of a run: only the entry's own R_INTERFACE_* settings plus the caller's engine and state dir
// (a caller's R_INTERFACE_CLOCK or R_INTERFACE_TEXT_SUBPIXEL must not leak in)
function entryEnv(entry) {
	const env = { ...BASE_ENV, R_INTERFACE_EPOCH: EPOCH };
	// The frozen fonts (--freeze-fonts), not the Studio install's and the cache's
	if (FROZEN_FONTS) env.R_INTERFACE_FONT_ROOT = FONTS;
	for (const [key, value] of Object.entries(entry.env)) if (value !== null && value !== undefined) env[key] = value;
	return env;
}

function engineArgs(entry, extra) {
	const argv = [...engineBaseArgs(), `--${entry.kind}`, entry.file, "--roots", entry.roots.join(";")];
	for (const [key, value] of Object.entries(entry.options)) argv.push(`--${key}`, String(value));
	if (entry.snapshots) argv.push("--snapshot-dir", entry.snapshots);
	else argv.push("--no-snapshots");
	return [...argv, ...extra];
}

// Normalization

const STATE_DIR = stateDir();
function dirPlaceholder(dir) {
	const leading = dir.startsWith("\\\\") ? String.raw`[\\/]{2}` : dir.startsWith("/") || dir.startsWith("\\") ? String.raw`[\\/]+` : "";
	const body = dir.split(/[\\/]+/).filter(Boolean).map(part => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(String.raw`[\\/]+`);
	return new RegExp(`${leading}${body}[\\\\/]+`, "gi");
}
const STATE_PLACEHOLDER = isDefaultStateDir(STATE_DIR) ? null : [dirPlaceholder(STATE_DIR), "<repo>/.cache/"];

// The Studio install's version folder changes with every Studio update
// (…/Roblox/Versions/version-<hash>/content/, with or without a doubled slash): outputs name its content
// folder <studio-content>/ and the rest of it (ExtraContent/: BuilderIcons) <studio>/, so an update
// doesn't change every digest (2026-09-30: 81 fast entries differed only in the content path; 2026-10-08:
// 71 stories and compares in the ExtraContent path)
const STUDIO = String.raw`[A-Za-z]:[\\/]+(?:[^"\\/]+[\\/]+)*?Roblox[\\/]+Versions[\\/]+version-[0-9a-f]+[\\/]+`;
const STUDIO_CONTENT = new RegExp(`${STUDIO}content[\\\\/]+`, "gi");
const STUDIO_ROOT = new RegExp(STUDIO, "gi");

// The frozen fonts read as the files they froze: studio/ as the install, assets/ as the default cache
const fontsPath = (...parts) => new RegExp(path.join(FONTS, ...parts).split(/[\\/]+/).map(part => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(String.raw`[\\/]+`) + String.raw`[\\/]+`, "gi");

let PLACEHOLDERS = [];
let FROZEN_FONTS = null;
let FONT_PLACEHOLDERS = [];
let DIGEST = null;

function buildNormalization() {
	// (a frozen inputs folder other than the checkout's reads as the checkout's out/golden, in each spelling's separators:
	// a compares replay's file under it then names the path a checkout's run records)
	const golden = ["<repo>", ...path.relative(ROOT, GOLDEN).split(path.sep)];
	PLACEHOLDERS = [
		...(isDefaultStateDir(STATE_DIR) ? [] : [[STATE_DIR, "<repo>/.cache"]]),
		[PROJECT, "<project>"],
		...(INPUTS !== GOLDEN ? [[INPUTS, golden]] : []),
		[ROOT, "<repo>"],
	].flatMap(([dir, name]) => {
		const named = separator => (Array.isArray(name) ? name.join(separator) : name);
		return [[dir, named(path.sep)], [dir.split(path.sep).join("/"), named("/")], [dir.split(path.sep).join("\\\\"), named("\\\\")]];
	});
	FROZEN_FONTS = frozenFonts();
	FONT_PLACEHOLDERS = [
		[fontsPath("studio", "content"), "<studio-content>/"],
		[fontsPath("studio"), "<studio>/"],
		[fontsPath("assets"), "<repo>/.cache/assets/"],
	];
	// The same folders and texts for the engine's own digest of a scene (native/src/engine/golden.rs normalizes as
	// normalizeText does): each folder a regular expression above names, as what its spelling starts with (0 nothing,
	// 1 separators, 2 exactly two), its parts and its placeholder, in the order they are replaced; then PLACEHOLDERS.
	// null when a part is not plain ASCII (how a regular expression matches other letters in any case is its own):
	// the scenes are digested here then.
	const fonts = (to, ...parts) => {
		const names = path.join(FONTS, ...parts).split(/[\\/]+/);
		return names[0] === "" ? { lead: 1, parts: names.slice(1), to } : { lead: 0, parts: names, to };
	};
	const folders = [fonts("<studio-content>/", "studio", "content"), fonts("<studio>/", "studio"), fonts("<repo>/.cache/assets/", "assets")];
	if (STATE_PLACEHOLDER) {
		const lead = STATE_DIR.startsWith("\\\\") ? 2 : STATE_DIR.startsWith("/") || STATE_DIR.startsWith("\\") ? 1 : 0;
		folders.push({ lead, parts: STATE_DIR.split(/[\\/]+/).filter(Boolean), to: STATE_PLACEHOLDER[1] });
	}
	DIGEST = folders.some(folder => !folder.parts.length || folder.parts.some(part => !part || /[^\x20-\x7e]/.test(part)))
		? null
		: { folders, literals: PLACEHOLDERS };
}

function configurePaths({ inputs, out, recorded, manifest } = {}) {
	const rawInputs = inputs && inputs !== true ? inputs : process.env.R_INTERFACE_GOLDEN_INPUTS;
	const rawOut = out && out !== true ? out : process.env.R_INTERFACE_GOLDEN_OUT;
	const rawRecorded = recorded && recorded !== true ? recorded : process.env.R_INTERFACE_GOLDEN_RECORDED;
	const rawManifest = manifest && manifest !== true ? manifest : process.env.R_INTERFACE_GOLDEN_MANIFEST;
	INPUTS = rawInputs ? path.resolve(rawInputs) : GOLDEN;
	OUT = rawOut ? path.resolve(rawOut) : GOLDEN;
	RECORDED = rawRecorded ? path.resolve(rawRecorded) : OUT;
	MANIFEST = rawManifest ? path.resolve(rawManifest) : DEFAULT_MANIFEST;
	PROJECT = path.join(INPUTS, "project");
	SNAPSHOTS = path.join(INPUTS, "snapshots", SNAPSHOT_NAME);
	FONTS = path.join(INPUTS, "fonts");
	VERIFIED = path.join(OUT, "verified.json");
	DURATIONS = path.join(OUT, "durations.json");
	buildNormalization();
	return { inputs: INPUTS, out: OUT, recorded: RECORDED, manifest: MANIFEST, project: PROJECT, snapshots: SNAPSHOTS, fonts: FONTS, digest: DIGEST };
}
// --check-digests: how the engine's digests compared with this script's
function createDigestCheck() {
	return { equal: 0, differ: [], unmade: new Map(), fallbacks: new Map() };
}
let DIGEST_CHECK = null;
// (tests: the tally --check-digests starts)
const setDigestCheck = check => (DIGEST_CHECK = check);
function noteDigestFallback(reason, check = DIGEST_CHECK) {
	if (!check) return;
	check.fallbacks.set(reason, (check.fallbacks.get(reason) ?? 0) + 1);
}
function summarizeDigestCheck(check, { supported = true, unsupportedReason = null, limit = 12 } = {}) {
	const compared = check.equal + check.differ.length;
	const fallbackTotal = [...check.fallbacks.values()].reduce((sum, count) => sum + count, 0);
	const unmadeTotal = [...check.unmade.values()].reduce((sum, count) => sum + count, 0);
	const errors = [];
	if (!supported) errors.push(unsupportedReason || "engine lacks native digest support");
	if (compared === 0) errors.push("compared 0 native digests");
	if (check.differ.length > 0) errors.push(`${check.differ.length} native digest(s) differed`);
	const unmade = [...check.unmade].map(([why, count]) => `${count}: ${why}`).join("; ");
	const fallbacks = [...check.fallbacks].map(([why, count]) => `${count}: ${why}`).join("; ");
	let text = `engine digests: ${compared} native comparisons (${check.equal} equal, ${check.differ.length} differ)`;
	text += `; fallbacks: ${fallbackTotal}${fallbacks ? ` (${fallbacks})` : ""}`;
	if (unmadeTotal) text += `; unmade: ${unmadeTotal} (${unmade})`;
	if (check.differ.length) text += check.differ.slice(0, limit).map(where => `\n  ${where}`).join("");
	if (!supported || compared === 0) {
		const reasons = errors.filter(reason => !reason.endsWith("differed"));
		if (reasons.length) text += `\n  CHECK FAILED: ${reasons.join("; ")}`;
	}
	return { ok: errors.length === 0, compared, fallbackTotal, unmadeTotal, errors, text };
}
// Entries whose digest by the engine was not the recorded one while this script's is
const DIGESTS_DISAGREED = [];
// Live entries whose first digested pass mismatched or disagreed with the engine digest:
// preserved as a failing result even if a diagnostic full-scene rerun happens to match expected.
const LIVE_MISMATCH = new WeakMap();

function normalizeText(text) {
	const hasSlash = text.includes("/") || text.includes("\\");
	const hasAddr = text.includes(": 0x");
	if (!hasSlash && !hasAddr) return text;
	let result = text;
	if (hasSlash) {
		for (const [from, to] of FONT_PLACEHOLDERS) result = result.replace(from, to);
		if (STATE_PLACEHOLDER) result = result.replace(STATE_PLACEHOLDER[0], STATE_PLACEHOLDER[1]);
		for (const [from, to] of PLACEHOLDERS) {
			if (result.includes(from)) result = result.split(from).join(to);
		}
		if (/roblox/i.test(result)) result = result.replace(STUDIO_CONTENT, "<studio-content>/").replace(STUDIO_ROOT, "<studio>/");
	}
	if (hasAddr) result = result.replace(/\b(table|function|thread|userdata|buffer): 0x[0-9a-fA-F]+/g, "$1: 0x?");
	return result;
}

function normalizeValue(value) {
	if (typeof value === "string") return normalizeText(value);
	if (Array.isArray(value)) {
		for (let i = 0; i < value.length; i++) value[i] = normalizeValue(value[i]);
		return value;
	}
	if (value && typeof value === "object") {
		const keys = Object.keys(value);
		let sorted = true;
		for (let i = 0; i < keys.length; i++) {
			// Match the slow path's behavior for own `__proto__` keys (result["__proto__"] = ...).
			if (keys[i] === "__proto__" || (i > 0 && keys[i - 1] > keys[i])) {
				sorted = false;
				break;
			}
		}
		if (sorted) {
			for (let i = 0; i < keys.length; i++) {
				const key = keys[i];
				value[key] = normalizeValue(value[key]);
			}
			return value;
		}
		const result = {};
		for (const key of keys.sort()) result[key] = normalizeValue(value[key]);
		return result;
	}
	return value;
}

// An EditableImage a scene draws is a file named by the engine's process id and its count of such images
// (<repo>/.cache/editable-images/<pid>-<n>.png), so by the batch worker and by what it ran before: a scene
// names its editable images by their order of creation, editable-images/0.png onwards
const EDITABLE_IMAGE = /editable-images\/\d+-\d+\.png/g;
function nameEditableImages(scene) {
	if (!Array.isArray(scene.images) || !scene.images.some(uri => typeof uri === "string" && uri.search(EDITABLE_IMAGE) >= 0)) return scene;
	const text = JSON.stringify(scene);
	const count = name => Number(name.slice(name.lastIndexOf("-") + 1, -".png".length));
	const names = [...new Set(text.match(EDITABLE_IMAGE))].sort((a, b) => count(a) - count(b));
	const named = JSON.parse(text.replace(EDITABLE_IMAGE, name => `editable-images/${names.indexOf(name)}.png`));
	named.images.sort();
	return named;
}

function normalizeScene(scene) {
	const copy = nameEditableImages(normalizeValue(scene));
	if (copy.diagnostics) {
		delete copy.diagnostics.timings;
		// (advice on what to mount, made from the failure the output already records: native/src/rojo.rs)
		delete copy.diagnostics.hint;
		for (const key of ["fonts", "missingFontAssets"]) {
			if (Array.isArray(copy.diagnostics[key])) copy.diagnostics[key] = [...copy.diagnostics[key]].sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
		}
	}
	return copy;
}

function normalizeReply(reply) {
	const copy = { ...reply };
	delete copy.timings;
	delete copy.stepTime;
	// The simulation profile's counters (engine::profile; counters.inputDetail / simulationDetail) are
	// profiling data like the timings: deferredJobs varies between runs of one build (handler jobs of
	// instances the collector freed or not yet, which the Luau GC schedules), scenes do not
	if (copy.counters) {
		copy.counters = { ...copy.counters };
		delete copy.counters.inputDetail;
		delete copy.counters.simulationDetail;
	}
	if (copy.diagnostics) copy.diagnostics = normalizeScene({ diagnostics: copy.diagnostics }).diagnostics;
	return normalizeValue(copy);
}

const digest = value => createHash("sha256").update(JSON.stringify(value)).digest("hex");
// An entry's digest: the engine's own of a scene it did not send (runScene), else this script's of the output
// (the one runLive made of a session to compare it, where it did)
const DIGEST_OF = new WeakMap();
const digestOf = now => now.engineDigest ?? DIGEST_OF.get(now) ?? digest(now);

// `expected`: the entry's recorded digest when the scene itself is only needed if it is another (a check, not a
// recording). A threaded runner then answers with its own digest of the scene (--check-digests above) and keeps
// the scene: the entry is { status: "scene", engineDigest } when that is the recorded one, and the scene, which the
// runner then sends (or the entry run again, where it kept none), when it is not.
async function runScene(entry, worker, expected = null) {
	if (worker) {
		const digested = Boolean(expected) && worker.digests === true && DIGEST !== null;
		if (DIGEST_CHECK && expected && !digested) {
			noteDigestFallback(worker.digests !== true ? "worker lacks scene digest support" : "non-ASCII digest path");
		}
		let engineDigest = null;
		for (const ask of digested ? [true, false] : [false]) {
			let sceneLine = null;
			const answer = await worker.run(engineArgs(entry, []), batchEnv(entry), {
				inline: true,
				digest: ask ? (DIGEST_CHECK ? { ...DIGEST, scene: true } : { ...DIGEST, keep: true }) : null,
				onLine(line) {
					if (line.startsWith(BATCH_SCENE)) sceneLine = line.slice(BATCH_SCENE.length);
				},
			});
			if (answer === "timeout") return { status: "timeout" };
			// A failed run (or a worker that went away): again in a process of its own, whose message
			// (its stderr) is the entry's
			if (!answer || answer.code !== 0) {
				if (DIGEST_CHECK && ask) noteDigestFallback("scene worker failed; subprocess fallback");
				break;
			}
			if (ask && sceneLine === null && typeof answer.digest === "string") {
				// --check-digests asked for the scene with its digest: a digest alone is not that answer, and is
				// not taken as the entry's (the run again, with its scene)
				if (DIGEST_CHECK) {
					answer.release?.();
					noteDigestFallback("runner answered a digest without the scene it was asked for");
					continue;
				}
				if (answer.digest === expected) {
					answer.release?.();
					return { status: "scene", engineDigest: answer.digest, missingFontAssets: answer.missingFontAssets };
				}
				// Not the recorded scene by the engine's digest: the scene itself decides and explains. The runner
				// kept it; without that the entry runs again for it.
				engineDigest = answer.digest;
				sceneLine = (await answer.scene?.()) ?? null;
			}
			if (sceneLine !== null) {
				const now = { status: "scene", scene: normalizeScene(JSON.parse(sceneLine)) };
				if (ask && DIGEST_CHECK) {
					if (typeof answer.digest !== "string") DIGEST_CHECK.unmade.set(answer.undigested, (DIGEST_CHECK.unmade.get(answer.undigested) ?? 0) + 1);
					else if (answer.digest === digest(now)) DIGEST_CHECK.equal++;
					else {
						// Where the text the engine digested stops being this script's: the run again, for that text
						const again = await worker.run(engineArgs(entry, []), batchEnv(entry), { inline: true, digest: { ...DIGEST, text: true } });
						const [engine, script] = [typeof again?.canonical === "string" ? again.canonical : "", JSON.stringify(now)];
						let at = 0;
						while (at < engine.length && at < script.length && engine[at] === script[at]) at++;
						const around = text => JSON.stringify(text.slice(Math.max(0, at - 60), at + 60));
						DIGEST_CHECK.differ.push(`${keyOf(entry)}\n    at ${at}: engine ${around(engine)}\n    ${" ".repeat(String(at).length)}     script ${around(script)}`);
					}
				} else if (engineDigest !== null && digest(now) === expected) DIGESTS_DISAGREED.push(keyOf(entry));
				return now;
			}
			if (!ask || typeof answer.digest !== "string") break;
		}
	} else if (DIGEST_CHECK && expected) {
		noteDigestFallback("no batch worker (--no-batch)");
	}
	const scratch = path.join(OUT, "tmp", String(process.pid), `${entry.corpus}-${entry.name.replace(/[\\/:*?"<>|]/g, "_")}.json`);
	fs.mkdirSync(path.dirname(scratch), { recursive: true });
	fs.rmSync(scratch, { force: true });
	const result = await run(engineArgs(entry, ["--out", scratch]), { env: entryEnv(entry) });
	if (result.timedOut) return { status: "timeout" };
	if (result.status !== 0 || !fs.existsSync(scratch)) {
		// A failed run is recorded as such (with the engine's message): it must fail the same way
		return { status: "failed", exit: result.status, message: normalizeText(result.stderr.trim().split(/\r?\n/).filter(line => !line.startsWith("r-interface: ")).slice(-3).join("\n")) };
	}
	const scene = JSON.parse(fs.readFileSync(scratch, "utf8"));
	fs.rmSync(scratch, { force: true });
	return { status: "scene", scene: normalizeScene(scene) };
}

function digestSceneWithNodeCache(scene, nodeStrings) {
	if (!Array.isArray(scene.nodes) || !nodeStrings) return digest(scene);
	const hash = createHash("sha256");
	hash.update("{");
	const keys = Object.keys(scene);
	let first = true;
	for (let i = 0; i < keys.length; i++) {
		const key = keys[i];
		const val = scene[key];
		if (val === undefined) continue;
		if (!first) hash.update(",");
		first = false;
		hash.update(JSON.stringify(key));
		hash.update(":");
		if (key === "nodes") {
			hash.update("[");
			for (let j = 0; j < nodeStrings.length; j++) {
				if (j > 0) hash.update(",");
				hash.update(nodeStrings[j]);
			}
			hash.update("]");
		} else {
			hash.update(JSON.stringify(val));
		}
	}
	hash.update("}");
	return hash.digest("hex");
}

// `checked`: --check-digests' tally and the entry's name, for a session whose scenes come with the engine's
// digests of them
function makeLiveTracker(checked = null) {
	// Presentation snapshots list every ScrollingFrame with a layout record, unparented ones included
	// until the engine's instance collector frees them (its timing follows the Luau GC): only rows of
	// frames the client holds are compared (as the former Luau-vs-Rust harness did)
	const held = new Set();
	const frames = [], scenes = [];
	let ready = null, lastScene = null, lastSceneDigest = null, nodeStrings = null, count = 0, disagreed = false;
	const track = reply => {
		for (const node of asArray(reply.delta?.nodes)) held.add(node.id);
		for (const id of asArray(reply.delta?.removed)) held.delete(id);
		if (reply.presentation && Array.isArray(reply.presentation.scrolls)) {
			reply = { ...reply, presentation: { ...reply.presentation, scrolls: reply.presentation.scrolls.filter(row => held.has(row.id)) } };
		}
		return normalizeReply(reply);
	};
	return {
		count: () => count,
		pushLine(line) {
			if (!line.startsWith("@@R-INTERFACE ")) return;
			let reply;
			try {
				reply = JSON.parse(line.slice("@@R-INTERFACE ".length));
			} catch (error) {
				reply = { type: "error", message: `unparsable reply line (${line.length} bytes): ${error.message}` };
			}
			if (count++ === 0) ready = track(reply);
			else if (reply.type === "scene") {
				if (reply.last === true) {
					// The last scene of a session whose scenes came as the engine's digests of them (runLive): the
					// entry records it whole, and this script's digest of it must be the engine's
					lastScene = normalizeScene(reply.scene);
					nodeStrings = null;
					if (digest(lastScene) !== lastSceneDigest) disagreed = true;
				} else if (typeof reply.digest === "string" && reply.scene === undefined) {
					lastScene = null;
					nodeStrings = null;
					lastSceneDigest = reply.digest;
					scenes.push(lastSceneDigest);
				} else if (reply.same) {
					scenes.push(lastSceneDigest);
				} else if (reply.patch) {
					let keysChanged = false;
					if (Array.isArray(reply.patch.del)) {
						for (const key of reply.patch.del) {
							delete lastScene[key];
							keysChanged = true;
						}
					}
					if (reply.patch.set) {
						for (const [key, val] of Object.entries(reply.patch.set)) {
							if (!(key in lastScene)) keysChanged = true;
							if (key === "diagnostics") {
								lastScene.diagnostics = normalizeScene({ diagnostics: val }).diagnostics;
							} else if (key === "nodes") {
								lastScene.nodes = normalizeValue(val);
								nodeStrings = Array.isArray(lastScene.nodes) ? lastScene.nodes.map(node => JSON.stringify(node)) : null;
							} else {
								lastScene[key] = normalizeValue(val);
							}
						}
					}
					if (reply.patch.nodesPatch) {
						const { len, set } = reply.patch.nodesPatch;
						lastScene.nodes.length = len;
						if (nodeStrings) nodeStrings.length = len;
						for (const [idx, node] of set) {
							const normalized = normalizeValue(node);
							lastScene.nodes[idx] = normalized;
							if (nodeStrings) nodeStrings[idx] = JSON.stringify(normalized);
						}
					}
					if (keysChanged) {
						const sorted = {};
						for (const key of Object.keys(lastScene).sort()) sorted[key] = lastScene[key];
						lastScene = sorted;
					}
					lastSceneDigest = digestSceneWithNodeCache(lastScene, nodeStrings);
					scenes.push(lastSceneDigest);
				} else {
					lastScene = normalizeScene(reply.scene);
					const hasEditable = Array.isArray(lastScene.images) && lastScene.images.some(uri => typeof uri === "string" && uri.includes("editable-images/"));
					nodeStrings = !hasEditable && Array.isArray(lastScene.nodes) ? lastScene.nodes.map(node => JSON.stringify(node)) : null;
					lastSceneDigest = digestSceneWithNodeCache(lastScene, nodeStrings);
					scenes.push(lastSceneDigest);
					// (a scene sent with the engine's digest of it, or with why it made none: --check-digests)
					if (checked && typeof reply.undigested === "string") checked.tally.unmade.set(reply.undigested, (checked.tally.unmade.get(reply.undigested) ?? 0) + 1);
					else if (checked && typeof reply.digest === "string") {
						if (reply.digest === lastSceneDigest) checked.tally.equal++;
						else checked.tally.differ.push(`${checked.name} scene ${scenes.length - 1}: engine ${reply.digest}, script ${lastSceneDigest}`);
					}
				}
			} else frames.push(track(reply));
		},
		// Whether the engine's digest of the session's last scene was not this script's
		disagreed: () => disagreed,
		result: output => ({ status: "live", ready, frames, scenes, lastScene, output }),
	};
}

// `expected`: the entry's recorded digest when the scenes themselves are only needed if it is another (a check,
// not a recording). A threaded runner then answers each `scene` command with its own digest of that scene
// (native/src/engine/golden.rs) and sends the last scene alone, whole. A session that is not the recorded one that
// way runs again with its scenes sent, which decides and explains it.
async function runLive(entry, worker, expected = null) {
	const [width, height] = entry.options.viewport.split("x").map(Number);
	const events = entry.events ?? [
		// the retired live-protocol check's default script: hover, scroll, hover elsewhere
		{ frame: 5, type: "move", x: width / 2, y: height / 2 },
		...Array.from({ length: 12 }, (_, i) => ({ frame: 8 + i * 3, type: "wheel", notches: -1, dx: 0, dy: 100, x: width / 2, y: height / 2 })),
		{ frame: 50, type: "move", x: width / 3, y: height / 3 },
		{ frame: 60, type: "move", x: width / 4, y: height / 5 },
	];
	const commands = [];
	for (let frame = 0; frame < entry.frames; frame++) {
		const batch = events.filter(event => event.frame === frame && (!entry.noInput || event.type === "control")).map(({ frame: _, ...event }) => event);
		const presentation = entry.presentation ? { presentation: { version: 1, seq: frame, scrolls: [] } } : {};
		const cmd = { cmd: "frame", dt: entry.dt, events: batch, ...presentation };
		if (entry.cadence !== null && entry.cadence !== undefined) cmd.cadence = entry.cadence;
		commands.push(cmd);
		commands.push({ cmd: "scene" });
	}
	commands.push({ cmd: "quit" });
	if (worker) {
		const digested = Boolean(expected) && worker.sessionDigests === true && DIGEST !== null;
		if (DIGEST_CHECK && expected && !digested) {
			noteDigestFallback(worker.sessionDigests !== true ? "worker lacks session digest support" : "non-ASCII digest path");
		}
		let firstMismatch = null;
		for (const ask of digested ? [true, false] : [false]) {
			const tracker = makeLiveTracker(ask && DIGEST_CHECK ? { tally: DIGEST_CHECK, name: keyOf(entry) } : null);
			const answer = await worker.run(engineArgs(entry, ["--session", "1", "--verbose"]), batchEnv(entry), {
				commands,
				dedupScenes: true,
				digest: ask ? (DIGEST_CHECK ? { ...DIGEST, scene: true } : DIGEST) : null,
				onLine: line => tracker.pushLine(line),
			});
			if (answer === "timeout") {
				if (firstMismatch) {
					DIGEST_OF.set(firstMismatch.now, firstMismatch.value);
					LIVE_MISMATCH.set(firstMismatch.now, {
						firstDigest: firstMismatch.value,
						expected,
						disagreed: firstMismatch.disagreed,
						rerunMatched: false,
						rerunFailed: "timeout",
					});
					return firstMismatch.now;
				}
				return { status: "timeout" };
			}
			// A failed run (or a worker that went away): again in a process of its own, whose message is the entry's
			// (unless a first digested pass already mismatched, which must never be discarded).
			if (!answer || answer.code !== 0 || !tracker.count()) {
				if (firstMismatch) {
					DIGEST_OF.set(firstMismatch.now, firstMismatch.value);
					LIVE_MISMATCH.set(firstMismatch.now, {
						firstDigest: firstMismatch.value,
						expected,
						disagreed: firstMismatch.disagreed,
						rerunMatched: false,
						rerunFailed: answer ? `exit ${answer.code}` : "worker exited",
					});
					return firstMismatch.now;
				}
				if (DIGEST_CHECK && ask) noteDigestFallback("live worker failed; subprocess fallback");
				break;
			}
			const stderr = typeof answer.stderr === "string" ? answer.stderr : "";
			const output = stderr.split(/\r?\n/).filter(line => line.startsWith("[warn] ") || line.startsWith("[error] ")).map(normalizeText);
			const now = tracker.result(output);
			// (--check-digests: every scene came with its digest, and the digests in `now` are this script's)
			if (ask && !DIGEST_CHECK) {
				const value = digest(now);
				const disagreed = tracker.disagreed();
				if (value === expected && !disagreed) {
					DIGEST_OF.set(now, value);
					return now;
				}
				// First live-session digest pass mismatched or disagreed: preserve it as a failing result
				// and run the full-scene pass strictly to collect diagnostic diff output.
				firstMismatch = { now, value, disagreed };
				continue;
			}
			if (firstMismatch) {
				const rerunValue = digest(now);
				if (rerunValue === expected) {
					DIGESTS_DISAGREED.push(keyOf(entry));
					DIGEST_OF.set(firstMismatch.now, firstMismatch.value);
					LIVE_MISMATCH.set(firstMismatch.now, {
						firstDigest: firstMismatch.value,
						expected,
						disagreed: firstMismatch.disagreed,
						rerunMatched: true,
						diagnostic: now,
					});
					return firstMismatch.now;
				}
				DIGEST_OF.set(now, rerunValue);
				LIVE_MISMATCH.set(now, {
					firstDigest: firstMismatch.value,
					expected,
					disagreed: firstMismatch.disagreed,
					// Both passes made one digest, the engine's of every scene being this script's: the session is
					// simply not the recorded one (withCloudFonts lets such a run recover with its fonts)
					agreed: !firstMismatch.disagreed && rerunValue === firstMismatch.value,
					rerunMatched: false,
					diagnostic: now,
				});
				return now;
			}
			return now;
		}
	} else if (DIGEST_CHECK && expected) {
		noteDigestFallback("no batch worker (--no-batch)");
	}
	const input = commands.map(cmd => JSON.stringify(cmd)).join("\n") + "\n";
	const result = await run(engineArgs(entry, ["--session", "1", "--verbose"]), { env: entryEnv(entry), input });
	if (result.timedOut) return { status: "timeout" };
	const tracker = makeLiveTracker();
	for (const line of result.stdout.split("\n")) tracker.pushLine(line.endsWith("\r") ? line.slice(0, -1) : line);
	if (!tracker.count()) return { status: "failed", exit: result.status, message: normalizeText(result.stderr.trim().split(/\r?\n/).slice(-3).join("\n")) };
	const output = result.stderr.split(/\r?\n/).filter(line => line.startsWith("[warn] ") || line.startsWith("[error] ")).map(normalizeText);
	return tracker.result(output);
}

// Comparison (the categories of the former Luau-vs-Rust harness)

const isEmptyContainer = value => value !== null && typeof value === "object" && Object.keys(value).length === 0;
const asArray = value => (Array.isArray(value) ? value : isEmptyContainer(value) || value === undefined || value === null ? [] : [value]);

function deepEqual(a, b) {
	if (a === b) return true;
	if (isEmptyContainer(a) && isEmptyContainer(b)) return true;
	if (typeof a === "number" && typeof b === "number") return Object.is(a, b) || (Number.isNaN(a) && Number.isNaN(b));
	if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
	if (Array.isArray(a) !== Array.isArray(b)) return false;
	const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
	for (const key of keys) if (!deepEqual(a[key], b[key])) return false;
	return true;
}

const GEOMETRY_FIELDS = new Set(["rect", "clip", "matrix", "absolute", "scale", "text", "scroll", "clipOwners", "rotationCull", "culled", "rotation", "turned"]);

function compareScenes(golden, now) {
	const diffs = { status: [], output: [], structure: [], properties: [], geometry: [], layers: [], scene: [], diagnostics: [] };
	if (golden.status !== now.status) diffs.status.push({ golden: golden.status, now: now.status });
	if (golden.failure !== now.failure) diffs.status.push({ field: "failure", golden: golden.failure, now: now.failure });
	const outA = asArray(golden.diagnostics?.output), outB = asArray(now.diagnostics?.output);
	for (let index = 0; index < Math.max(outA.length, outB.length); index++) {
		if (!deepEqual(outA[index], outB[index])) diffs.output.push({ index, golden: outA[index] ?? null, now: outB[index] ?? null });
	}
	const nodesA = asArray(golden.nodes), nodesB = asArray(now.nodes);
	if (nodesA.length !== nodesB.length) diffs.structure.push({ field: "nodes", golden: nodesA.length, now: nodesB.length });
	for (let index = 0; index < Math.min(nodesA.length, nodesB.length); index++) {
		const a = nodesA[index], b = nodesB[index];
		for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
			if (deepEqual(a[key], b[key])) continue;
			const kind = GEOMETRY_FIELDS.has(key) ? "geometry" : ["id", "class", "name", "path", "parent", "order", "visible"].includes(key) ? "structure" : "properties";
			diffs[kind].push({ node: `${a.path ?? a.name} (#${index + 1})`, field: key, golden: a[key] ?? null, now: b[key] ?? null });
		}
	}
	if (!deepEqual(golden.layers, now.layers)) diffs.layers.push({ golden: golden.layers, now: now.layers });
	for (const key of ["version", "viewport", "background", "fonts", "images", "source"]) {
		if (!deepEqual(golden[key], now[key])) diffs.scene.push({ field: key, golden: golden[key] ?? null, now: now[key] ?? null });
	}
	for (const key of new Set([...Object.keys(golden.diagnostics ?? {}), ...Object.keys(now.diagnostics ?? {})])) {
		if (key !== "output" && !deepEqual(golden.diagnostics?.[key], now.diagnostics?.[key])) diffs.diagnostics.push({ field: key, golden: golden.diagnostics?.[key] ?? null, now: now.diagnostics?.[key] ?? null });
	}
	return Object.fromEntries(Object.entries(diffs).filter(([, list]) => list.length));
}

function explain(golden, now) {
	if (golden.status !== now.status) return { result: { golden: golden.status, now: now.status, message: now.message ?? golden.message } };
	if (golden.status === "scene") return compareScenes(golden.scene, now.scene);
	if (golden.status === "failed") return { failure: { golden: golden.message, now: now.message } };
	const found = {};
	if (!deepEqual(golden.ready, now.ready)) found.ready = keysDiffering(golden.ready, now.ready);
	const count = Math.max(golden.frames.length, now.frames.length);
	for (let index = 0; index < count; index++) {
		if (!deepEqual(golden.frames[index], now.frames[index])) {
			found.reply = { frame: index, keys: keysDiffering(golden.frames[index] ?? {}, now.frames[index] ?? {}) };
			break;
		}
	}
	const scene = golden.scenes.findIndex((value, index) => value !== now.scenes[index]);
	if (scene >= 0 || golden.scenes.length !== now.scenes.length) found.scene = { frame: scene >= 0 ? scene : Math.min(golden.scenes.length, now.scenes.length) };
	if (golden.lastScene && now.lastScene && !deepEqual(golden.lastScene, now.lastScene)) found.lastScene = compareScenes(golden.lastScene, now.lastScene);
	if (!deepEqual(golden.output, now.output)) {
		const at = golden.output.findIndex((line, index) => line !== now.output[index]);
		found.output = { index: at, golden: golden.output[at] ?? null, now: now.output[at] ?? null, counts: [golden.output.length, now.output.length] };
	}
	return found;
}

function keysDiffering(a, b) {
	const keys = [];
	for (const key of new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})])) {
		if (deepEqual(a?.[key], b?.[key])) continue;
		if (key === "delta" && a?.delta && b?.delta) keys.push(...keysDiffering(a.delta, b.delta).map(inner => `delta.${inner}`));
		else keys.push(key);
	}
	return keys;
}

// Golden files

const goldenFile = entry => path.join(OUT, entry.corpus, `${entry.name}.json.gz`);
function recordedGoldenFile(entry) {
	for (const base of new Set([RECORDED, OUT, INPUTS])) {
		const candidate = path.join(base, entry.corpus, `${entry.name}.json.gz`);
		if (fs.existsSync(candidate)) return candidate;
	}
	return goldenFile(entry);
}
const keyOf = entry => `${entry.corpus}/${entry.name}`;

// Unchanged entries (out/golden/verified.json): an entry whose output was identical to its golden output is
// not run again while nothing it reads has changed: the engine binary and its base arguments, this script,
// the entry (its file, options, environment, the files they name, a live run's script), its golden digest,
// the frozen project, snapshots and fonts (frozen.json, compares.json, the fonts manifest), data/, fixtures/,
// the probes and the Studio install (the engine looks for its @2x textures). --rerun runs every entry.
let VERIFIED = path.join(OUT, "verified.json");
// Each entry's last run time (out/golden/durations.json): the longest start first, so the run does not end
// waiting on a few long ones
let DURATIONS = path.join(OUT, "durations.json");
configurePaths();

const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");

function readJson(file, fallback) {
	try {
		return JSON.parse(fs.readFileSync(file, "utf8"));
	} catch {
		return fallback;
	}
}

function writeJson(file, value) {
	fs.mkdirSync(path.dirname(file), { recursive: true });
	const temporary = `${file}.${process.pid}.tmp`;
	fs.writeFileSync(temporary, JSON.stringify(value));
	fs.renameSync(temporary, file);
}

function fileDigest(file) {
	try {
		return sha256(fs.readFileSync(file));
	} catch {
		return null;
	}
}

function treeDigest(dir) {
	const hash = createHash("sha256");
	const walk = relative => {
		let items;
		try {
			items = fs.readdirSync(path.join(dir, relative), { withFileTypes: true });
		} catch {
			return;
		}
		for (const item of items.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
			const child = path.join(relative, item.name);
			if (item.isDirectory()) walk(child);
			else if (item.isFile()) hash.update(child).update("\0").update(fs.readFileSync(path.join(dir, child))).update("\0");
		}
	};
	walk("");
	return hash.digest("hex");
}

// The engine binary's digest, kept in out/golden/engine.json while the file's size and times stay the same: the
// binary is about a hundred megabytes, read and hashed by every run before
function engineDigest() {
	const cache = path.join(OUT, "engine.json");
	let stamp = null;
	try {
		const stat = fs.statSync(ENGINE, { bigint: true });
		stamp = { file: path.resolve(ENGINE), size: String(stat.size), modified: String(stat.mtimeNs), changed: String(stat.ctimeNs) };
	} catch {
		return null;
	}
	const kept = readJson(cache, null);
	if (kept && typeof kept.digest === "string" && Object.keys(stamp).every(key => kept[key] === stamp[key])) return kept.digest;
	const value = fileDigest(ENGINE);
	try {
		fs.mkdirSync(OUT, { recursive: true });
		if (value) writeJson(cache, { ...stamp, digest: value });
	} catch {}
	return value;
}

// What every entry of this run reads besides its own files
function runContext() {
	const text = file => {
		try {
			return fs.readFileSync(file, "utf8");
		} catch {
			return null;
		}
	};
	return sha256(JSON.stringify({
		engine: engineDigest(),
		arguments: engineBaseArgs(),
		script: fileDigest(fileURLToPath(import.meta.url)),
		frozen: text(path.join(INPUTS, "frozen.json")),
		compares: text(path.join(INPUTS, "compares.json")),
		fonts: text(path.join(FONTS, "manifest.json")),
		data: treeDigest(path.join(ROOT, "data")),
		fixtures: treeDigest(path.join(ROOT, "fixtures")),
		probes: treeDigest(path.join(ROOT, "tools", "engine", "probes")),
		studio: studioContentRoots(),
		stateDir: STATE_DIR,
	}));
}

function entryDigest(entry, context, expected) {
	const relative = file => path.relative(ROOT, file).split(path.sep).join("/");
	const named = [entry.file, entry.options.actions, entry.options.controls, entry.env.R_INTERFACE_CLOCK, entry.env.R_INTERFACE_ORDER].filter(value => typeof value === "string" && value);
	const live = entry.live ? { frames: entry.frames, dt: entry.dt, cadence: entry.cadence, events: entry.events, noInput: Boolean(entry.noInput), presentation: Boolean(entry.presentation) } : null;
	return sha256(JSON.stringify({
		context, expected, key: keyOf(entry), kind: entry.kind, file: relative(entry.file), roots: entry.roots.map(relative),
		snapshots: entry.snapshots ? relative(entry.snapshots) : null, options: entry.options, env: entry.env, live,
		files: named.map(file => [file, fileDigest(file)]),
	}));
}

function readManifest() {
	try {
		return JSON.parse(fs.readFileSync(MANIFEST, "utf8"));
	} catch {
		return { entries: {} };
	}
}

function writeManifest(manifest) {
	fs.mkdirSync(path.dirname(MANIFEST), { recursive: true });
	const entries = Object.fromEntries(Object.keys(manifest.entries).sort().map(key => [key, manifest.entries[key]]));
	fs.writeFileSync(MANIFEST, JSON.stringify({ ...manifest, entries }, null, "\t") + "\n");
}

function summarize(found, limit) {
	const lines = [];
	for (const [kind, list] of Object.entries(found)) {
		const items = Array.isArray(list) ? list : [list];
		lines.push(`    ${kind}${Array.isArray(list) ? `: ${list.length}` : ""}`);
		for (const item of items.slice(0, limit)) lines.push(`      ${JSON.stringify(item).slice(0, 400)}`);
	}
	return lines.join("\n");
}

const liveMismatchVerdict = found => (found.afterCloudFonts
	? "DIFFERS (the engine's digests of a live-session pass were not this script's before its cloud fonts arrived; the run with them matched expected)"
	: "DIFFERS (first live-session digest pass failed; diagnostic full-scene rerun matched expected)");

async function main() {
	const args = parseArgs(process.argv.slice(2));
	configurePaths({ inputs: args.inputs, out: args.out, recorded: args.recorded, manifest: args.manifest });
	if (args.timeout && args.timeout !== true) TIMEOUT = Number(args.timeout);
	if (args["no-batch"]) BATCH = false;
	const threaded = BATCH && !args["no-threads"];
	if (args["check-digests"]) DIGEST_CHECK = createDigestCheck();
	if (args.freeze || args["freeze-fonts"]) {
		if (INPUTS !== OUT) throw new Error("--freeze / --freeze-fonts cannot write to an external --inputs folder; run in that checkout or omit --inputs");
		const studio = typeof args["freeze-fonts"] === "string" ? args["freeze-fonts"] : undefined;
		if (args.freeze) freeze(studio);
		else freezeFonts(studio);
		// Freezing alone (before recording): nothing else to do
		if (!args.write) return;
	}
	ENGINE = await ensureEngine();
	RUNNER = threaded ? describeRunner() : null;
	const shownFonts = path.relative(ROOT, FONTS).startsWith("..") ? FONTS : path.relative(ROOT, FONTS);
	console.log(FROZEN_FONTS ? `fonts: ${shownFonts} (frozen ${FROZEN_FONTS.frozen} from ${path.basename(FROZEN_FONTS.studio)})`
		: `fonts: the Studio install's and the asset cache's (${path.join(STATE_DIR, "assets")}; not frozen: --freeze-fonts)`);
	const corpora = args.all ? ["fixtures", "stories", "compares", "live"]
		: args.corpus && args.corpus !== true ? String(args.corpus).split(",") : ["fixtures", "live"];
	const fast = Boolean(args.fast);
	let entries = [];
	const skippedCorpora = [];
	for (const corpus of fast ? ["fixtures", "live"] : corpora) {
		if (!fast && !frozen()) {
			skippedCorpora.push(corpus);
			const shownInputs = path.relative(ROOT, INPUTS).startsWith("..") ? INPUTS : path.relative(ROOT, INPUTS);
			console.log(`${corpus}: skipped (no frozen project in ${shownInputs}; record one with --write --freeze or pass --inputs <dir>)`);
			continue;
		}
		if (corpus === "fixtures") entries.push(...fixtureEntries(fast));
		else if (corpus === "stories") entries.push(...storyEntries());
		else if (corpus === "compares") entries.push(...compareEntries());
		else if (corpus === "live") entries.push(...liveEntries(fast));
		else throw new Error(`unknown corpus ${corpus}`);
	}
	const filter = args.filter && args.filter !== true ? String(args.filter).toLowerCase() : null;
	if (filter) entries = entries.filter(entry => keyOf(entry).toLowerCase().includes(filter));
	const manifest = readManifest();
	const write = Boolean(args.write);
	if (!write) fs.rmSync(path.join(OUT, "failed"), { recursive: true, force: true });
	const limit = args.verbose ? 40 : 4;
	// Engine runs are separate processes: about half the cores by default (R_INTERFACE_JOBS / --jobs override)
	const jobs = Math.max(1, Number(args.jobs) || Number(process.env.R_INTERFACE_JOBS) || Math.max(6, Math.min(16, Math.floor(os.availableParallelism() / 2))));
	const started = Date.now();
	let same = 0, differ = 0, missing = 0, unchanged = 0, missingInputs = 0, timedOut = 0, next = 0, printed = 0;
	const results = new Array(entries.length);
	const badEnds = [];
	const print = () => {
		while (printed < entries.length && results[printed]) {
			const { entry, verdict, detail } = results[printed++];
			if (verdict !== "same" || args.verbose) console.log(`${keyOf(entry)}: ${verdict}${detail ? `\n${detail}` : ""}`);
		}
	};
	// Entries verified identical by an earlier run of this engine on these inputs are not run again
	// (--check-digests always forces execution so native digest comparisons are never skipped via warm cache).
	const reuse = !write && !args.rerun && !DIGEST_CHECK;
	const verified = readJson(VERIFIED, { schema: 1, entries: {} });
	if (verified.schema !== 1 || typeof verified.entries !== "object") Object.assign(verified, { schema: 1, entries: {} });
	const context = runContext();
	const digests = entries.map(entry => (manifest.entries[keyOf(entry)] ? entryDigest(entry, context, manifest.entries[keyOf(entry)].digest) : null));
	// Longest first by the last run's times, live sessions first among entries never timed (results are
	// still reported in entry order). Fall back to INPUTS/durations.json on a first run in a fresh output dir.
	const durations = readJson(DURATIONS, null) ?? (INPUTS !== OUT ? readJson(path.join(INPUTS, "durations.json"), {}) : {});
	const estimate = index => durations[keyOf(entries[index])] ?? (entries[index].live ? Infinity : 0);
	const order = entries.map((_, index) => index).sort((a, b) => estimate(b) - estimate(a) || a - b);
	await Promise.all(Array.from({ length: Math.min(jobs, entries.length) }, async () => {
		const worker = !BATCH ? null : RUNNER ? pooledWorker(jobs) : new BatchWorker();
		try {
		while (next < entries.length) {
			const index = order[next++];
			const entry = entries[index];
			const key = keyOf(entry);
			if (reuse && digests[index] && verified.entries[key] === digests[index]) {
				same++;
				unchanged++;
				results[index] = { entry, verdict: "same", detail: "" };
				print();
				continue;
			}
			const t0 = performance.now();
			const recorded = write ? null : manifest.entries[key]?.digest ?? null;
			const { now, value, liveMismatch, identical } = await runEntry(entry, worker, recorded, write);
			durations[key] = Math.round(performance.now() - t0);
			let verdict, detail = "";
			delete verified.entries[key];
			const absent = missingFonts(now).map(id => {
				const fontKey = String(id);
				if (fontFailures.has(fontKey)) return `${fontKey} (${fontFailures.get(fontKey)})`;
				if (fetchedFonts.has(fontKey)) return `${fontKey} (fetched to ${path.dirname(fetchedFonts.get(fontKey))}, not read by engine)`;
				return fontKey;
			});
			if (now.status === "timeout") timedOut++;
			if (absent.length) missingInputs++;
			if (write) {
				fs.mkdirSync(path.dirname(goldenFile(entry)), { recursive: true });
				fs.writeFileSync(goldenFile(entry), zlib.gzipSync(JSON.stringify(now)));
				manifest.entries[key] = { digest: value, status: now.status === "scene" ? now.scene.status : now.status };
				verdict = `recorded (${manifest.entries[key].status})`;
				if (absent.length) verdict += `; missing cloud font inputs: ${absent.join(", ")}`;
				same++;
			} else if (!manifest.entries[key]) {
				verdict = "no golden (record with --write)";
				missing++;
			} else if (identical) {
				verdict = absent.length ? `same (missing cloud font inputs: ${absent.join(", ")})` : "same";
				same++;
				if (digests[index]) verified.entries[key] = digests[index];
			} else {
				differ++;
				const file = recordedGoldenFile(entry);
				if (fs.existsSync(file)) {
					const golden = JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString("utf8"));
					const found = explain(golden, now);
					if (liveMismatch) {
						found.liveDigestMismatch = {
							firstDigest: liveMismatch.firstDigest,
							expected: liveMismatch.expected,
							disagreed: liveMismatch.disagreed,
							...(liveMismatch.agreed === true ? { agreed: true } : {}),
							rerunMatched: liveMismatch.rerunMatched,
							...(liveMismatch.afterCloudFonts ? { afterCloudFonts: true } : {}),
							...(liveMismatch.rerunFailed ? { rerunFailed: liveMismatch.rerunFailed } : {}),
						};
					}
					verdict = liveMismatch?.rerunMatched
						? liveMismatchVerdict(liveMismatch)
						: digest(golden) === manifest.entries[key].digest ? "DIFFERS" : "DIFFERS (out/golden is not the recorded output: digest only)";
					detail = summarize(found, limit);
				} else {
					verdict = liveMismatch?.rerunMatched
						? liveMismatchVerdict(liveMismatch)
						: "DIFFERS (digest; no recorded output in out/golden to explain it)";
				}
				if (absent.length) verdict += `; cloud fonts it could not get: ${absent.join(", ")}`;
				fs.mkdirSync(path.join(OUT, "failed", entry.corpus), { recursive: true });
				fs.writeFileSync(path.join(OUT, "failed", entry.corpus, `${entry.name.replace(/[\\/]/g, "__")}.json.gz`), zlib.gzipSync(JSON.stringify(now)));
			}
			results[index] = { entry, verdict, detail };
			print();
		}
		} finally {
			const end = await worker?.close();
			if (end) badEnds.push(end);
		}
	}));
	// (the runners flush the module store as they end)
	for (const end of await Promise.all([...POOLS.values()].map(pool => pool.close()))) if (end) badEnds.push(end);
	if (write) {
		manifest.recorded = new Date().toISOString();
		if (frozen()) manifest.frozen = JSON.parse(fs.readFileSync(path.join(INPUTS, "frozen.json"), "utf8"));
		if (FROZEN_FONTS) manifest.fonts = { frozen: FROZEN_FONTS.frozen, studio: path.basename(FROZEN_FONTS.studio), files: Object.keys(FROZEN_FONTS.files).length };
		writeManifest(manifest);
	}
	fs.rmSync(path.join(OUT, "tmp", String(process.pid)), { recursive: true, force: true });
	writeJson(VERIFIED, verified);
	writeJson(DURATIONS, durations);
	const seconds = ((Date.now() - started) / 1000).toFixed(1);
	const ran = entries.length - unchanged;
	const notes = [];
	if (unchanged) notes.push(`${ran} run, ${unchanged} skipped as unchanged from an earlier run of this engine on unchanged inputs; --rerun runs all`);
	if (skippedCorpora.length) notes.push(`skipped corpora: ${skippedCorpora.join(", ")} (no frozen project)`);
	if (missingInputs) notes.push(`${missingInputs} entries could not get cloud font inputs`);
	if (timedOut) notes.push(`${timedOut} timed out`);
	if (badEnds.length) {
		console.log(`\n${badEnds.length} batch runner(s) did not end cleanly: ${badEnds.slice(0, 8).map(describeEnd).join("; ")}`);
		notes.push(`${badEnds.length} batch runner(s) did not end cleanly`);
	}
	if (DIGESTS_DISAGREED.length) {
		console.log(`\nthe engine's digest of a scene was not the recorded one where this script's is (native/src/engine/golden.rs must write what normalizeScene and JSON.stringify do; --check-digests checks every scene): ${DIGESTS_DISAGREED.slice(0, 8).join(", ")}${DIGESTS_DISAGREED.length > 8 ? `, and ${DIGESTS_DISAGREED.length - 8} more` : ""}`);
	}
	let digestSummary = null;
	if (DIGEST_CHECK) {
		const supported = Boolean(BATCH && RUNNER && (RUNNER.digest === true || RUNNER.sessionDigest === true) && DIGEST !== null);
		const unsupportedReason = !BATCH
			? "--no-batch disables native digests"
			: !RUNNER
				? "engine lacks threaded batch digest support"
				: DIGEST === null
					? "non-ASCII path disables native digest normalization"
					: "engine lacks native digest support";
		digestSummary = summarizeDigestCheck(DIGEST_CHECK, { supported, unsupportedReason, limit: limit * 3 });
		console.log(`\n${digestSummary.text}`);
	}
	const failedDir = path.relative(ROOT, path.join(OUT, "failed")).startsWith("..") ? path.join(OUT, "failed") : path.relative(ROOT, path.join(OUT, "failed"));
	console.log(`\n${write ? `${same} recorded` : `${same}/${entries.length} identical to the golden output${differ ? `, ${differ} differ (now: ${failedDir})` : ""}${missing ? `, ${missing} without golden` : ""}`} in ${seconds} s`
		+ (notes.length ? ` (${notes.join("; ")})` : ""));
	process.exit(differ || missing || badEnds.length || (digestSummary && !digestSummary.ok) ? 1 : 0);
}

export {
	BATCH_ANSWER,
	BATCH_SCENE,
	BatchPool,
	BatchWorker,
	LIVE_MISMATCH,
	SESSION_TAG,
	configurePaths,
	createDigestCheck,
	digest,
	digestOf,
	digestSceneWithNodeCache,
	makeLiveTracker,
	normalizeScene,
	normalizeText,
	normalizeValue,
	noteDigestFallback,
	parseBatchSceneLine,
	runEntry,
	runLive,
	runScene,
	setDigestCheck,
	summarizeDigestCheck,
	withCloudFonts,
};

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	main().catch(error => {
		console.error(error?.stack || error);
		process.exit(1);
	});
}
