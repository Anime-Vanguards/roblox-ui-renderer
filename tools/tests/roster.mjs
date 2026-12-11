// Several players' screens in one loopback run (native/src/engine/roster.rs, docs/render.md "Several players in one run"):
// examples/trade, where Ana offers an item, Bo sees the offer and accepts it, and the server checks both. Rendered through
// the CLI as each player sees it, in a process of its own and through the render service (which runs such a run in a VM of
// its own every time, the same scene); a trade never accepted fails the run by the server's late check; ids the run has no
// client of are refused, in a process and by the service's loaded projects and kept runs, and selectors outside a loopback
// run are usage errors; `r-interface compare` refuses several clients.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-roster-"));
const env = { ...process.env, R_INTERFACE_STATE_DIR: path.join(dir, "state"), R_INTERFACE_NO_SERVICE: "", R_INTERFACE_ISOLATED: "" };
const trade = path.join(root, "examples", "trade");
const base = {
	fixture: path.join(trade, "Offer.luau"),
	roots: path.join(trade, "src"),
	mode: "play",
	"run-context": "loopback",
	"server-harness": path.join(trade, "trade.harness.luau"),
	"client-profile": path.join(trade, "players.json"),
	actions: path.join(trade, "actions.json"),
	time: "1.2",
	"no-png": true,
};
const argv = options => Object.entries(options).flatMap(([key, value]) => (value === true ? [`--${key}`] : [`--${key}`, String(value)]));
const cli = (command, options) => spawnSync(process.execPath, ["cli/r-interface.mjs", command, ...argv(options), "--json"], { cwd: root, encoding: "utf8", windowsHide: true, env: { ...env, R_INTERFACE_NO_SERVICE: "1" } });
const scene = out => JSON.parse(fs.readFileSync(path.join(out, "scene.json"), "utf8"));
const text = (value, suffix) => value.nodes.find(node => String(node.path).endsWith(suffix))?.props?.text;
const timeless = out => {
	const value = scene(out);
	delete value.diagnostics.timings;
	return JSON.stringify(value);
};

const client = await import("../../cli/client.mjs");
try {
	// Bo's phone, after the trade: his own window, his viewport, every side's lines with whose they are
	const bo = path.join(dir, "bo");
	const done = cli("render", { ...base, "render-client": 93, out: bo });
	assert.equal(done.status, 0, done.stderr);
	const summary = JSON.parse(done.stdout);
	assert.equal(summary.status, "ok", summary.failure);
	assert.deepEqual(summary.viewport, { width: 844, height: 390, scale: 1.5 });
	const boScene = scene(bo);
	assert.equal(text(boScene, "PlayerGui.TradeGui.Trade.Status"), "Traded with Ana");
	assert.ok(!boScene.nodes.some(node => String(node.path).includes("StoryTarget")), "the story is Ana's");
	const lines = summary.output.lines;
	for (const line of ["[server] print: Ana offers Golden Sword to Bo", "[client 93] print: Bo sees: Ana offers you this", "[server] print: Bo accepts Golden Sword from Ana", "[server] print: trade checked: Ana (41) gave Golden Sword to Bo (93)"]) {
		assert.ok(lines.includes(line), `${line} in ${JSON.stringify(lines)}`);
	}
	const sides = boScene.diagnostics.output.map(entry => `${entry.side}${entry.userId ?? ""}`);
	assert.ok(sides.includes("server") && sides.includes("client41") && sides.includes("client93"), sides.join(" "));

	// Ana's screen is the story, at her own viewport; the run is the same session
	const ana = path.join(dir, "ana");
	const first = cli("render", { ...base, out: ana });
	assert.equal(first.status, 0, first.stderr);
	const anaScene = scene(ana);
	assert.equal(anaScene.viewport.width, 800);
	assert.equal(text(anaScene, "StoryTarget.Trade.Status"), "Bo accepted: traded");
	assert.deepEqual(anaScene.diagnostics.output, boScene.diagnostics.output);

	// Through the render service: a VM of its own each time, the same scene as a process of its own
	for (const name of ["served-1", "served-2"]) {
		const out = path.join(dir, name);
		const served = await client.render({ ...base, "render-client": 93, out }, { env });
		assert.ok(served.summary, served.error);
		assert.equal(timeless(out), timeless(bo), `${name}: the scene a process of its own writes`);
	}
	assert.match(fs.readFileSync(path.join(env.R_INTERFACE_STATE_DIR, "serve.log"), "utf8"), /several clients/);

	// A run of one client goes through the service's loaded projects and kept runs, which check the ids too (its client is
	// user 1): the service refuses, and the render in a process of its own after it does as well
	const { "client-profile": _, actions: __, ...one } = base;
	const servedOne = (extra, name) => client.render({ ...one, time: "0.5", ...extra, out: path.join(dir, name) }, { env });
	assert.ok((await servedOne({ "render-client": 1 }, "one-a")).summary);
	assert.ok((await servedOne({ "render-client": 1, time: "0.8" }, "one-b")).summary);
	const kept = await servedOne({ "render-client": 1, time: "1.0", actions: JSON.stringify([{ t: 0.9, type: "key", key: "A", client: 7 }]) }, "one-c");
	assert.match(kept.error, /--actions\[0\] \(key\) client: no client of the run is user 7 \(its clients: 1\)/);
	const loaded = await servedOne({ "render-client": 7 }, "one-d");
	assert.match(loaded.error, /--render-client: no client of the run is user 7 \(its clients: 1\)/);
	const log = fs.readFileSync(path.join(env.R_INTERFACE_STATE_DIR, "serve.log"), "utf8");
	assert.match(log, /kept run from 0\.5000 s/, "the second moment went on from the first");
	// (the kept run refuses, and so does the loaded project the service then runs from the start)
	assert.match(log, /failed going on from 0\.8000 s \(--actions\[0\] \(key\) client: no client of the run is user 7/);
	assert.match(log, /--render-client: no client of the run is user 7/);

	// Bo never accepts: the server's check after its yield fails the run
	const unaccepted = cli("render", { ...base, actions: JSON.stringify([{ t: 0.2, type: "click", node: "Trade.Offer" }]), out: path.join(dir, "unaccepted") });
	assert.equal(unaccepted.status, 2, unaccepted.stderr);
	assert.match(JSON.parse(unaccepted.stdout).failure, /the trade was not offered and accepted by 1 s/);

	// Usage errors before anything runs
	const usage = (command, options, pattern) => {
		const result = cli(command, options);
		assert.notEqual(result.status, 0, `${JSON.stringify(options)} ran`);
		assert.match(result.stderr, pattern);
		return result;
	};
	assert.equal(usage("render", { ...base, actions: JSON.stringify([{ type: "key", key: "A", client: 9.5 }]) }, /`client` must be a user id \(a whole number\), not 9\.5/).status, 64);
	assert.equal(usage("render", { fixture: base.fixture, roots: base.roots, "render-client": 93 }, /--render-client picks a client of a loopback run/).status, 64);
	usage("render", { ...base, "render-client": 5, out: path.join(dir, "unknown") }, /--render-client: no client of the run is user 5 \(its clients: 41, 93\)/);
	usage("render", { ...base, actions: JSON.stringify([{ type: "click", client: 7, node: "Trade.Accept" }]), out: path.join(dir, "unknown-action") }, /--actions\[0\] \(click\) client: no client of the run is user 7 \(its clients: 41, 93\)/);
	assert.equal(usage("compare", { ...base, out: path.join(dir, "compare") }, /compare: a --client-profile roster of several clients has no Studio or sim reference yet/).status, 64);
	console.log("roster: PASS (examples/trade as Ana and Bo see it, in a process and through the service; a late server check fails the run; unknown ids (in a process and the service's warm paths), non-loopback selectors and compare refused)");
} finally {
	await client.stop({ env });
	fs.rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
}
