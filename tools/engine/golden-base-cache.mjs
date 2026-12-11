#!/usr/bin/env node
// Shared commit-keyed cache for engine-against-engine golden base recordings.
//
// When verifying a change to the engine emulator against a base commit, every agent previously copied
// `out/golden` into a scratch worktree, built `r-interface` pinned to the base engine, and re-recorded
// every golden entry with `--write` before comparing against the new engine. This script caches the
// base engine's recorded `golden.json` + `.json.gz` outputs (~25 MB) keyed by:
//   (r-interface tree hash of fixtures/probes/data/golden.mjs, base engine commit/id, frozen inputs hash, corpus).
//
// Cache hits reuse the base recording in < 1 s (zero base build, zero base golden run, zero `out/golden`
// copy) while still giving full field-by-field `explain()` diffs via `golden.mjs --recorded`.
//
//   node tools/engine/golden-base-cache.mjs key --inputs <dir> --base-id <sha-or-id> [--all | --fast | --corpus ...]
//   node tools/engine/golden-base-cache.mjs prepare --inputs <dir> --base-id <sha-or-id> [--all | --fast]
//        [--engine <r-interface.exe>] [--jobs N] [--cache-dir <dir>]
//   node tools/engine/golden-base-cache.mjs compare --inputs <dir> --base-id <sha-or-id> [--all | --fast]
//        [--base-engine <exe>] --new-engine <exe> [--out <dir>] [--jobs N] [--cache-dir <dir>]

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { stateDir } from "../../cli/paths.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..", "..");
const GOLDEN_SCRIPT = path.join(HERE, "golden.mjs");
const MAX_CACHE_ENTRIES = 16;

export function defaultCacheDir(env = process.env) {
	if (env.R_INTERFACE_GOLDEN_CACHE_DIR) return path.resolve(env.R_INTERFACE_GOLDEN_CACHE_DIR);
	return path.join(stateDir(), "golden-cache");
}

function sha256(bytes) {
	return createHash("sha256").update(bytes).digest("hex");
}

function readTextOrNull(file) {
	try {
		return fs.readFileSync(file, "utf8");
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

export function corpusTag(opts) {
	if (opts.fast) return "fast";
	if (opts.all) return "all";
	if (opts.corpus) return String(opts.corpus).split(",").sort().join(",");
	return "fixtures,live";
}

export function computeCacheKey({ root = ROOT, inputs, baseId, mode, filter = null }) {
	const resolvedInputs = path.resolve(inputs);
	const payload = {
		v: 1,
		baseId: String(baseId),
		mode,
		filter: filter ? String(filter).toLowerCase() : null,
		script: sha256(fs.readFileSync(path.join(root, "tools", "engine", "golden.mjs"))),
		data: treeDigest(path.join(root, "data")),
		fixtures: treeDigest(path.join(root, "fixtures")),
		probes: treeDigest(path.join(root, "tools", "engine", "probes")),
		frozen: readTextOrNull(path.join(resolvedInputs, "frozen.json")),
		compares: readTextOrNull(path.join(resolvedInputs, "compares.json")),
		fonts: readTextOrNull(path.join(resolvedInputs, "fonts", "manifest.json")),
	};
	const digest = sha256(JSON.stringify(payload));
	const safeId = String(baseId).replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 24);
	return { digest, slug: `${safeId}-${mode.replace(/[^A-Za-z0-9_-]/g, "_")}-${digest.slice(0, 12)}`, payload };
}

export function parseArgs(argv) {
	const sub = argv[0];
	if (!["key", "prepare", "compare"].includes(sub)) {
		throw new Error("usage: node tools/engine/golden-base-cache.mjs <key|prepare|compare> --inputs <dir> --base-id <id> [options]");
	}
	const opts = { sub, all: false, fast: false, verbose: false, json: false };
	for (let i = 1; i < argv.length; i += 1) {
		const arg = argv[i];
		if (!arg.startsWith("--")) continue;
		const key = arg.slice(2);
		if (["all", "fast", "verbose", "json"].includes(key)) {
			opts[key] = true;
		} else {
			const val = argv[++i];
			if (val === undefined) throw new Error(`${arg} requires a value`);
			opts[key] = val;
		}
	}
	if (!opts.inputs) opts.inputs = process.env.R_INTERFACE_GOLDEN_INPUTS || path.join(ROOT, "out", "golden");
	if (!opts["base-id"]) throw new Error("--base-id <sha-or-id> is required");
	opts.inputs = path.resolve(opts.inputs);
	opts.cacheDir = opts["cache-dir"] ? path.resolve(opts["cache-dir"]) : defaultCacheDir();
	return opts;
}

function isReady(entryDir, expectedDigest) {
	try {
		const ready = JSON.parse(fs.readFileSync(path.join(entryDir, "ready.json"), "utf8"));
		return ready && ready.digest === expectedDigest && fs.existsSync(path.join(entryDir, "golden.json"));
	} catch {
		return false;
	}
}

function pruneCache(cacheDir, maxEntries = MAX_CACHE_ENTRIES) {
	try {
		const dirs = fs.readdirSync(cacheDir, { withFileTypes: true })
			.filter(entry => entry.isDirectory() && !entry.name.endsWith(".tmp"))
			.map(entry => {
				const full = path.join(cacheDir, entry.name);
				return { full, mtime: fs.statSync(full).mtimeMs };
			})
			.sort((a, b) => b.mtime - a.mtime);
		for (const stale of dirs.slice(maxEntries)) {
			fs.rmSync(stale.full, { recursive: true, force: true });
		}
	} catch {}
}

function goldenModeArgs(opts) {
	const args = [];
	if (opts.fast) args.push("--fast");
	else if (opts.all) args.push("--all");
	else if (opts.corpus) args.push("--corpus", opts.corpus);
	if (opts.jobs) args.push("--jobs", String(opts.jobs));
	if (opts.filter) args.push("--filter", opts.filter);
	if (opts.verbose) args.push("--verbose");
	return args;
}

function runGolden(args, { engine } = {}) {
	const env = { ...process.env };
	if (engine) env.R_INTERFACE_BIN = path.resolve(engine);
	const res = spawnSync(process.execPath, [GOLDEN_SCRIPT, ...args], { cwd: ROOT, env, stdio: "inherit", windowsHide: true });
	if (res.error) throw res.error;
	return res.status ?? 1;
}

export function prepareBase(opts) {
	const mode = corpusTag(opts);
	const key = computeCacheKey({ inputs: opts.inputs, baseId: opts["base-id"], mode, filter: opts.filter || null });
	const entryDir = path.join(opts.cacheDir, key.slug);
	const manifestPath = path.join(entryDir, "golden.json");
	if (isReady(entryDir, key.digest)) {
		try {
			const now = new Date();
			fs.utimesSync(entryDir, now, now);
		} catch {}
		return { hit: true, dir: entryDir, manifest: manifestPath, key: key.slug };
	}
	const engine = opts.engine || opts["base-engine"] || process.env.R_INTERFACE_BIN;
	if (!engine) {
		throw new Error(`golden base cache miss (${key.slug}) and no --engine / --base-engine was given to record it`);
	}
	fs.mkdirSync(opts.cacheDir, { recursive: true });
	const tempDir = `${entryDir}.${process.pid}.${Date.now().toString(36)}.tmp`;
	fs.mkdirSync(tempDir, { recursive: true });
	const tempManifest = path.join(tempDir, "golden.json");
	try {
		const code = runGolden([
			...goldenModeArgs(opts),
			"--rerun",
			"--write",
			"--inputs", opts.inputs,
			"--out", tempDir,
			"--manifest", tempManifest,
		], { engine });
		if (code !== 0) {
			throw new Error(`base golden recording failed with exit code ${code}`);
		}
		fs.writeFileSync(path.join(tempDir, "ready.json"), JSON.stringify({
			v: 1,
			digest: key.digest,
			baseId: opts["base-id"],
			mode,
			createdAt: new Date().toISOString(),
		}, null, "\t") + "\n");
		try {
			fs.renameSync(tempDir, entryDir);
		} catch {
			if (!isReady(entryDir, key.digest)) {
				fs.rmSync(entryDir, { recursive: true, force: true });
				fs.renameSync(tempDir, entryDir);
			} else {
				fs.rmSync(tempDir, { recursive: true, force: true });
			}
		}
		pruneCache(opts.cacheDir);
		return { hit: false, dir: entryDir, manifest: manifestPath, key: key.slug };
	} catch (error) {
		fs.rmSync(tempDir, { recursive: true, force: true });
		throw error;
	}
}

export function main(argv) {
	const opts = parseArgs(argv);
	const mode = corpusTag(opts);
	if (opts.sub === "key") {
		const key = computeCacheKey({ inputs: opts.inputs, baseId: opts["base-id"], mode, filter: opts.filter || null });
		const entryDir = path.join(opts.cacheDir, key.slug);
		const hit = isReady(entryDir, key.digest);
		const out = { key: key.slug, digest: key.digest, dir: entryDir, manifest: path.join(entryDir, "golden.json"), hit };
		if (opts.json) console.log(JSON.stringify(out, null, "\t"));
		else console.log(`${out.hit ? "HIT" : "MISS"} ${out.key} -> ${out.dir}`);
		return out.hit ? 0 : 1;
	}
	const base = prepareBase(opts);
	console.error(`golden-base-cache: ${base.hit ? "HIT" : "RECORDED"} ${base.key} -> ${base.dir}`);
	if (opts.sub === "prepare") {
		if (opts.json) console.log(JSON.stringify(base, null, "\t"));
		return 0;
	}
	if (!opts["new-engine"]) throw new Error("compare requires --new-engine <exe>");
	const outDir = opts.out ? path.resolve(opts.out) : path.join(ROOT, "out", "golden");
	return runGolden([
		...goldenModeArgs(opts),
		"--rerun",
		"--inputs", opts.inputs,
		"--recorded", base.dir,
		"--manifest", base.manifest,
		"--out", outDir,
	], { engine: opts["new-engine"] });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	try {
		process.exitCode = main(process.argv.slice(2));
	} catch (error) {
		console.error(`golden-base-cache: ${error.message}`);
		process.exitCode = 2;
	}
}
