import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import test from "node:test";
import {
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
	runEntry,
	runLive,
	runScene,
	setDigestCheck,
	summarizeDigestCheck,
	withCloudFonts,
} from "./golden.mjs";
import { computeCacheKey, corpusTag } from "./golden-base-cache.mjs";

function slowNormalizeValue(value) {
	if (typeof value === "string") return normalizeText(value);
	if (Array.isArray(value)) return value.map(slowNormalizeValue);
	if (value && typeof value === "object") {
		const result = {};
		for (const key of Object.keys(value).sort()) result[key] = slowNormalizeValue(value[key]);
		return result;
	}
	return value;
}

class FakeChild extends EventEmitter {
	constructor(handler) {
		super();
		this.pid = 0;
		this.exitCode = null;
		this.signalCode = null;
		this.stdin = new PassThrough();
		this.stdout = new PassThrough();
		this.stderr = new PassThrough();
		this.killed = false;
		let pending = "";
		this.stdin.setEncoding("utf8");
		this.stdin.on("data", chunk => {
			pending += chunk;
			let nl = pending.indexOf("\n");
			while (nl >= 0) {
				const line = pending.slice(0, nl).trim();
				pending = pending.slice(nl + 1);
				if (line) handler(this, JSON.parse(line));
				nl = pending.indexOf("\n");
			}
		});
	}

	kill(signal = "SIGKILL") {
		this.killed = true;
		this.signalCode = signal;
	}
}

test("BatchWorker recovers cleanly from a mid-batch timeout and ignores stale child events", async () => {
	let spawns = 0;
	let staleChild = null;
	const worker = new BatchWorker({
		timeoutMs: 40,
		spawnCommand() {
			spawns++;
			const generation = spawns;
			const child = new FakeChild((self, job) => {
				if (generation === 1) {
					// Hang job 1 past timeout; do NOT emit close immediately so stale close fires during job 2.
					staleChild = self;
					return;
				}
				// While job 2 is in flight on the replacement worker, fire stale stdout and close from child 1.
				if (job.argv[0] === "job-2" && staleChild) {
					const stale = staleChild;
					staleChild = null;
					stale.stdout.write(`${BATCH_SCENE}${job.id - 1} {"stale":true}\n`);
					stale.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id - 1, code: 0 })}\n`);
					stale.exitCode = 1;
					stale.emit("close", 1);
				}
				setTimeout(() => {
					self.stdout.write(`${BATCH_SCENE}${job.id} ${JSON.stringify({ job: job.argv[0], seq: job.id })}\n`);
					self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 0 })}\n`);
				}, 5);
			});
			return child;
		},
	});

	const r1 = await worker.run(["job-1"], {}, { inline: true });
	assert.equal(r1, "timeout");

	for (const name of ["job-2", "job-3", "job-4"]) {
		let scene = null;
		const answer = await worker.run([name], {}, {
			inline: true,
			onLine(line) {
				if (line.startsWith(BATCH_SCENE)) scene = JSON.parse(line.slice(BATCH_SCENE.length));
			},
		});
		assert.equal(answer?.code, 0, `${name} should succeed on replacement worker`);
		assert.deepEqual(scene, { job: name, seq: answer.id }, `${name} must get its own scene`);
	}
	assert.equal(spawns, 2);
	await worker.close(100);
});

test("BatchWorker rejects mismatched job id on answer or scene line", async () => {
	const worker = new BatchWorker({
		timeoutMs: 500,
		spawnCommand() {
			return new FakeChild((self, job) => {
				self.stdout.write(`${BATCH_SCENE}${job.id + 99} {"wrong":true}\n`);
				self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id + 99, code: 0 })}\n`);
			});
		},
	});
	let seenScene = false;
	const answer = await worker.run(["bad-id"], {}, {
		inline: true,
		onLine() {
			seenScene = true;
		},
	});
	assert.equal(answer, null, "mismatched job id must be rejected");
	assert.equal(seenScene, false, "mismatched scene line must not reach caller");
	await worker.close(100);
});

test("BatchWorker.close enforces its timeout when a worker ignores stdin EOF", async () => {
	let spawned = null;
	const worker = new BatchWorker({
		timeoutMs: 500,
		spawnCommand() {
			spawned = new FakeChild((self, job) => {
				self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 0 })}\n`);
			});
			return spawned;
		},
	});
	const res = await worker.run(["ok"], {});
	assert.equal(res?.code, 0);
	const started = Date.now();
	await worker.close(60);
	assert.ok(Date.now() - started < 1000, "close() must resolve after timeout instead of hanging");
	assert.equal(spawned.killed, true, "hung worker must be killed on close timeout");
});

test("BatchPool gives each of the jobs a runner runs side by side its own lines and answer", async () => {
	const held = [];
	const pool = new BatchPool({}, 4, {
		timeoutMs: 2000,
		spawnCommand() {
			return new FakeChild((self, job) => {
				assert.equal(job.timeout, 2, "the job carries its limit in seconds");
				held.push(job);
				if (held.length < 3) return;
				// Three jobs in flight: their lines come in any order, each naming its job
				const [scene, session, slow] = held;
				self.stdout.write(`${SESSION_TAG}${session.id} {"type":"ready"}\n`);
				self.stdout.write(`${BATCH_SCENE}${scene.id} {"job":"scene"}\n${SESSION_TAG}${session.id} {"type":"scene","same":true}\n`);
				self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: slow.id, code: 124, timeout: true })}\n`);
				self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: session.id, code: 0, stderr: "[warn] w" })}\n${BATCH_ANSWER}`);
				self.stdout.write(`${JSON.stringify({ id: scene.id, code: 0 })}\n`);
			});
		},
	});
	const lines = { scene: [], session: [], slow: [] };
	const [scene, session, slow] = await Promise.all([
		pool.run(["scene"], {}, { inline: true, onLine: line => lines.scene.push(line) }),
		pool.run(["session"], {}, { commands: [{ cmd: "quit" }], dedupScenes: true, onLine: line => lines.session.push(line) }),
		pool.run(["slow"], {}, { inline: true, onLine: line => lines.slow.push(line) }),
	]);
	assert.equal(scene?.code, 0);
	assert.deepEqual(lines.scene, [`${BATCH_SCENE}{"job":"scene"}`], "an inline scene reaches its job as a worker's does");
	assert.equal(session?.stderr, "[warn] w");
	assert.deepEqual(lines.session, ['@@R-INTERFACE {"type":"ready"}', '@@R-INTERFACE {"type":"scene","same":true}'], "session replies reach their job as a session's own lines");
	assert.equal(slow, "timeout", "a job the runner stopped at its limit timed out");
	assert.deepEqual(lines.slow, []);
	await pool.close(100);
});

test("BatchPool kills a runner that cannot stop a job and hands its other jobs back", async () => {
	let spawns = 0;
	const children = [];
	const pool = new BatchPool({}, 4, {
		timeoutMs: 30,
		graceMs: 30,
		spawnCommand() {
			const generation = ++spawns;
			const child = new FakeChild((self, job) => {
				// The first runner answers nothing: one job is stuck where no limit reaches it
				if (generation === 1) return;
				self.stdout.write(`${BATCH_SCENE}${job.id} ${JSON.stringify({ job: job.argv[0] })}\n${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 0 })}\n`);
			});
			children.push(child);
			return child;
		},
	});
	const stuck = pool.run(["stuck"], {}, { inline: true });
	await new Promise(resolve => setTimeout(resolve, 20));
	// (sent later: its own limit is not up when the runner goes)
	const other = pool.run(["other"], {}, { inline: true });
	assert.equal(await stuck, "timeout");
	assert.equal(await other, null, "a job the killed runner had not answered is run again by its caller");
	assert.equal(children[0].killed, true);
	// A stale answer of the killed runner reaches no job of the next one
	let scene = null;
	const next = pool.run(["next"], {}, { inline: true, onLine: line => (scene = JSON.parse(line.slice(BATCH_SCENE.length))) });
	children[0].stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: 3, code: 1 })}\n`);
	assert.equal((await next)?.code, 0);
	assert.deepEqual(scene, { job: "next" });
	assert.equal(spawns, 2);
	await pool.close(100);
});

test("normalizeValue fast path matches slow path including own __proto__ keys", () => {
	const inputs = [
		'{"a":1,"b":"plain","c":[true,null,"table: 0x1234abcd"]}',
		'{"z":1,"a":2,"nested":{"b":"x","a":"y"}}',
		// Sorted object with own __proto__ key ("__proto__" < "b")
		'{"__proto__":{"polluted":1},"b":"table: 0xdeadbeef"}',
		// Unsorted object with own __proto__ key
		'{"z":9,"__proto__":{"polluted":2},"a":"ok"}',
	];
	for (const raw of inputs) {
		const fast = normalizeValue(JSON.parse(raw));
		const slow = slowNormalizeValue(JSON.parse(raw));
		assert.equal(JSON.stringify(fast), JSON.stringify(slow), `mismatch on ${raw}`);
		assert.deepEqual(Object.keys(fast), Object.keys(slow), `own keys mismatch on ${raw}`);
		assert.equal(Object.hasOwn(fast, "__proto__"), Object.hasOwn(slow, "__proto__"), `own __proto__ mismatch on ${raw}`);
	}
});

test("normalizeText fast path matches full normalization on plain, address, and Studio paths", () => {
	assert.equal(normalizeText("plain label 123"), "plain label 123");
	assert.equal(normalizeText("table: 0x00ff12AB and function: 0x1234"), "table: 0x? and function: 0x?");
	assert.equal(
		normalizeText("C:/Studio/Roblox/Versions/version-0123456789abcdef/content/fonts/A.ttf"),
		"<studio-content>/fonts/A.ttf",
	);
	assert.equal(
		normalizeText("C:\\Studio\\Roblox\\Versions\\version-0123456789abcdef\\ExtraContent\\Icons.png"),
		"<studio>/ExtraContent\\Icons.png",
	);
});

test("makeLiveTracker rebuilds patched scenes identically to full unpatched scenes", () => {
	const fullScenes = [
		{
			version: 1,
			nodes: [
				{ id: 1, text: "hello", x: 0 },
				{ id: 2, text: "table: 0x1111", x: 10 },
				{ id: 3, text: "world", x: 20 },
				{ id: 4, text: "keep", x: 30 },
			],
			extra: "first",
			diagnostics: { output: [], timings: { total: 0.1 }, fonts: [{ key: "b" }, { key: "a" }] },
		},
		// Frame 2: identical scene
		{
			version: 1,
			nodes: [
				{ id: 1, text: "hello", x: 0 },
				{ id: 2, text: "table: 0x2222", x: 10 },
				{ id: 3, text: "world", x: 20 },
				{ id: 4, text: "keep", x: 30 },
			],
			extra: "first",
			diagnostics: { output: [], timings: { total: 0.2 }, fonts: [{ key: "a" }, { key: "b" }] },
		},
		// Frame 3: single node updated + key deleted + key added
		{
			version: 1,
			nodes: [
				{ id: 1, text: "hello", x: 0 },
				{ id: 2, text: "userdata: 0x3333", x: 15 },
				{ id: 3, text: "world", x: 20 },
				{ id: 4, text: "keep", x: 30 },
			],
			added: "yes",
			diagnostics: { output: ["msg"], timings: { total: 0.3 }, fonts: [{ key: "b" }, { key: "a" }] },
		},
		// Frame 4: nodes shrink (with another address string that normalizes identically)
		{
			version: 1,
			nodes: [
				{ id: 1, text: "hello", x: 0 },
				{ id: 2, text: "userdata: 0x4444", x: 15 },
			],
			added: "yes",
			diagnostics: { output: ["msg"], timings: { total: 0.4 }, fonts: [{ key: "a" }, { key: "b" }] },
		},
		// Frame 5: full nodes replacement
		{
			version: 1,
			nodes: [
				{ id: 10, text: "replaced-1", x: 1 },
				{ id: 11, text: "replaced-2", x: 2 },
			],
			added: "yes",
			diagnostics: { output: ["msg"], timings: { total: 0.5 }, fonts: [{ key: "a" }, { key: "b" }] },
		},
		// Frame 6: editable image fallback
		{
			version: 1,
			images: ["editable-images/999-2.png", "editable-images/999-1.png"],
			nodes: [{ id: 10, image: "editable-images/999-2.png" }],
			diagnostics: { output: [] },
		},
	];

	const fullTracker = makeLiveTracker();
	const patchedTracker = makeLiveTracker();
	const readyLine = `@@R-INTERFACE ${JSON.stringify({ type: "ready", controls: {} })}`;
	fullTracker.pushLine(readyLine);
	patchedTracker.pushLine(readyLine);

	for (const scene of fullScenes) {
		fullTracker.pushLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", scene })}`);
	}
	const patchedReplies = [
		{ type: "scene", scene: fullScenes[0] },
		{ type: "scene", same: true },
		{
			type: "scene",
			patch: {
				del: ["extra"],
				set: { added: "yes", diagnostics: fullScenes[2].diagnostics },
				nodesPatch: { len: 4, set: [[1, fullScenes[2].nodes[1]]] },
			},
		},
		{
			type: "scene",
			patch: {
				nodesPatch: { len: 2, set: [] },
			},
		},
		{
			type: "scene",
			patch: {
				set: { nodes: fullScenes[4].nodes },
			},
		},
		{ type: "scene", scene: fullScenes[5] },
	];
	for (const reply of patchedReplies) {
		patchedTracker.pushLine(`@@R-INTERFACE ${JSON.stringify(reply)}`);
	}

	const fullRes = fullTracker.result([]);
	const patchedRes = patchedTracker.result([]);
	assert.deepEqual(patchedRes.scenes, fullRes.scenes, "every patched frame digest must equal full scene digest");
	assert.deepEqual(patchedRes.lastScene, fullRes.lastScene, "final scene must equal full scene");

	// Also verify digestSceneWithNodeCache matches plain digest().
	const normalized = normalizeScene(structuredClone(fullScenes[0]));
	const nodeStrings = normalized.nodes.map(n => JSON.stringify(n));
	assert.equal(digestSceneWithNodeCache(normalized, nodeStrings), digest(normalized));
});

test("makeLiveTracker lists a session's scenes by the engine's digests of them and takes its last scene whole", () => {
	const scenes = [
		{ version: 1, nodes: [{ id: 1, text: "table: 0x1111" }], diagnostics: { output: [], timings: { total: 0.1 } } },
		{ version: 1, nodes: [{ id: 1, text: "table: 0x2222" }, { id: 2 }], diagnostics: { output: [], timings: { total: 0.2 } } },
		{ version: 1, images: ["editable-images/9-2.png"], nodes: [{ id: 3, image: "editable-images/9-2.png" }], diagnostics: { output: [] } },
	];
	const line = reply => `@@R-INTERFACE ${JSON.stringify(reply)}`;
	const start = [line({ type: "ready", controls: {} }), line({ type: "frame", frame: 1 })];
	const track = (replies, checked = null) => {
		const tracker = makeLiveTracker(checked);
		for (const text of [...start, ...replies.map(line)]) tracker.pushLine(text);
		return tracker;
	};
	// The session with every scene sent: the first twice, the one with an editable image, the second
	const expected = track([0, 0, 2, 1].map(index => ({ type: "scene", scene: scenes[index] }))).result([]);

	// The engine's digest of a scene is this script's of the scene as it normalizes it
	const own = index => digest(normalizeScene(structuredClone(scenes[index])));
	const digested = track([
		{ type: "scene", digest: own(0) },
		{ type: "scene", digest: own(0) },
		{ type: "scene", undigested: "the checker names a scene's editable images by their order", scene: scenes[2] },
		{ type: "scene", digest: own(1) },
		{ type: "scene", last: true, scene: scenes[1] },
	]);
	assert.deepEqual(digested.result([]), expected);
	assert.equal(digested.disagreed(), false);
	assert.equal(digested.count(), 7);

	// A last scene that is not the one the engine digested
	assert.equal(track([{ type: "scene", digest: own(0) }, { type: "scene", last: true, scene: scenes[1] }]).disagreed(), true);

	// --check-digests: every scene with the engine's digest of it, or with why it made none
	const tally = { equal: 0, differ: [], unmade: new Map() };
	const checked = track([
		{ type: "scene", digest: own(0), scene: scenes[0] },
		{ type: "scene", digest: own(0), scene: scenes[0] },
		{ type: "scene", undigested: "why", scene: scenes[2] },
		{ type: "scene", digest: "0".repeat(64), scene: scenes[1] },
	], { tally, name: "live/session" });
	assert.deepEqual(checked.result([]), expected);
	assert.equal(tally.equal, 2);
	assert.deepEqual(tally.differ, [`live/session scene 3: engine ${"0".repeat(64)}, script ${own(1)}`]);
	assert.deepEqual([...tally.unmade], [["why", 1]]);
});

test("runLive never discards a first live-session digest mismatch when full-scene rerun happens to match", async () => {
	const goodScene = { version: 1, nodes: [{ id: 1, text: "ok" }], diagnostics: { output: [] } };
	const badScene = { version: 1, nodes: [{ id: 1, text: "bad" }], diagnostics: { output: [] } };
	const goodDigest = digest(normalizeScene(structuredClone(goodScene)));
	const badDigest = digest(normalizeScene(structuredClone(badScene)));
	const expectedResult = {
		status: "live",
		ready: normalizeValue({ type: "ready" }),
		frames: [normalizeValue({ type: "frame", frame: 1 })],
		scenes: [goodDigest],
		lastScene: normalizeScene(structuredClone(goodScene)),
		output: [],
	};
	const expectedDigest = digest(expectedResult);
	const entry = {
		corpus: "live",
		name: "flaky-session",
		kind: "fixture",
		file: "fixtures/test.luau",
		roots: [],
		snapshots: null,
		options: { viewport: "400x300" },
		env: {},
		live: true,
		frames: 1,
		dt: 1 / 60,
		events: [],
	};

	// Case 1: first digested pass returns a mismatched scene digest, second full-scene pass returns expected
	let calls = 0;
	const workerMismatch = {
		sessionDigests: true,
		async run(_argv, _env, { digest: askDigest, onLine }) {
			calls++;
			onLine(`@@R-INTERFACE ${JSON.stringify({ type: "ready" })}`);
			onLine(`@@R-INTERFACE ${JSON.stringify({ type: "frame", frame: 1 })}`);
			if (askDigest) {
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", digest: badDigest })}`);
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", last: true, scene: badScene })}`);
			} else {
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", scene: goodScene })}`);
			}
			return { code: 0, stderr: "" };
		},
	};
	const res1 = await runLive(entry, workerMismatch, expectedDigest);
	assert.equal(calls, 2, "must run diagnostic full-scene rerun after first mismatch");
	assert.notEqual(digestOf(res1), expectedDigest, "first mismatch digest must be preserved, never overwritten by rerun");
	const meta1 = LIVE_MISMATCH.get(res1);
	assert.ok(meta1, "first mismatch must be flagged in LIVE_MISMATCH");
	assert.equal(meta1.rerunMatched, true);
	assert.equal(meta1.firstDigest, digestOf(res1));

	// Case 2: first digested pass has last-scene disagreement (tracker.disagreed() === true) even if rerun matches
	calls = 0;
	const workerDisagreed = {
		sessionDigests: true,
		async run(_argv, _env, { digest: askDigest, onLine }) {
			calls++;
			onLine(`@@R-INTERFACE ${JSON.stringify({ type: "ready" })}`);
			onLine(`@@R-INTERFACE ${JSON.stringify({ type: "frame", frame: 1 })}`);
			if (askDigest) {
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", digest: goodDigest })}`);
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", last: true, scene: badScene })}`);
			} else {
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", scene: goodScene })}`);
			}
			return { code: 0, stderr: "" };
		},
	};
	const res2 = await runLive(entry, workerDisagreed, expectedDigest);
	assert.equal(calls, 2);
	const meta2 = LIVE_MISMATCH.get(res2);
	assert.ok(meta2, "disagreed live pass must be flagged in LIVE_MISMATCH");
	assert.equal(meta2.disagreed, true);
	assert.equal(meta2.rerunMatched, true);
});

test("summarizeDigestCheck requires engine support and non-zero native comparisons and reports named fallbacks", () => {
	// Zero comparisons must fail even with 0 diffs
	const empty = createDigestCheck();
	const emptySummary = summarizeDigestCheck(empty, { supported: true });
	assert.equal(emptySummary.ok, false);
	assert.match(emptySummary.text, /0 native comparisons/);
	assert.match(emptySummary.text, /compared 0 native digests/);

	// Unsupported engine must fail explicitly
	const unsupported = createDigestCheck();
	noteDigestFallback("worker lacks scene digest support", unsupported);
	const unsupSummary = summarizeDigestCheck(unsupported, { supported: false, unsupportedReason: "engine lacks threaded batch digest support" });
	assert.equal(unsupSummary.ok, false);
	assert.match(unsupSummary.text, /fallbacks: 1 \(1: worker lacks scene digest support\)/);
	assert.match(unsupSummary.text, /engine lacks threaded batch digest support/);

	// Non-zero equal comparisons with 0 diffs succeeds and prints explicit counts
	const passing = createDigestCheck();
	passing.equal = 42;
	noteDigestFallback("editable image", passing);
	const passSummary = summarizeDigestCheck(passing, { supported: true });
	assert.equal(passSummary.ok, true);
	assert.equal(passSummary.compared, 42);
	assert.match(passSummary.text, /42 native comparisons \(42 equal, 0 differ\); fallbacks: 1 \(1: editable image\)/);
});

test("BatchPool retains bounded worker stderr on failure/panic without losing diagnostics", async () => {
	const pool = new BatchPool({}, 2, {
		timeoutMs: 2000,
		spawnCommand() {
			return new FakeChild((self, job) => {
				// Emit > 8 KiB noise followed by a panic message on stderr
				self.stderr.write("x".repeat(12000) + "\nthread panicked at 'boom-diagnostic'\n");
				self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 101, error: "the run panicked" })}\n`);
			});
		},
	});
	const answer = await pool.run(["panic-job"], {}, { inline: true });
	assert.equal(answer?.code, 101);
	assert.ok(pool.lastStderr.length <= 8192, "stderr buffer must be bounded");
	assert.match(pool.lastStderr, /boom-diagnostic/);
	assert.match(answer.workerStderr, /boom-diagnostic/);
	await pool.close(100);
});

const liveEntry = name => ({
	corpus: "live",
	name,
	kind: "fixture",
	file: "fixtures/test.luau",
	roots: [],
	snapshots: null,
	options: { viewport: "400x300" },
	env: {},
	live: true,
	frames: 1,
	dt: 1 / 60,
	events: [],
});

// A live session of `frames` frames as a runner answers it: `scenes()` is the scene of each frame now, and
// `engineDigest(scene, index)` what the runner says its digest is (this script's own unless a test makes it lie)
function liveWorker(scenes, engineDigest = scene => digest(normalizeScene(structuredClone(scene)))) {
	const asks = [];
	return {
		asks,
		sessionDigests: true,
		async run(_argv, _env, { digest: askDigest, onLine }) {
			asks.push(Boolean(askDigest));
			const list = scenes();
			onLine(`@@R-INTERFACE ${JSON.stringify({ type: "ready" })}`);
			list.forEach((scene, index) => {
				onLine(`@@R-INTERFACE ${JSON.stringify({ type: "frame", frame: index + 1 })}`);
				if (!askDigest) onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", scene })}`);
				else {
					onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", digest: engineDigest(scene, index) })}`);
					if (index === list.length - 1) onLine(`@@R-INTERFACE ${JSON.stringify({ type: "scene", last: true, scene })}`);
				}
			});
			return { code: 0, stderr: "" };
		},
	};
}

// The recorded digest of a live session whose every frame shows `scene`
function recordedLive(scene, frames = 1) {
	const normalized = normalizeScene(structuredClone(scene));
	return digest({
		status: "live",
		ready: normalizeValue({ type: "ready" }),
		frames: Array.from({ length: frames }, (_, index) => normalizeValue({ type: "frame", frame: index + 1 })),
		scenes: Array.from({ length: frames }, () => digest(normalized)),
		lastScene: normalized,
		output: [],
	});
}

const GOOD_SCENE = { version: 1, nodes: [{ id: 1, text: "ok" }], diagnostics: { output: [] } };
const STARVED_SCENE = { version: 1, nodes: [{ id: 1, text: "fallback" }], diagnostics: { output: [], missingFontAssets: [12187365364] } };

test("runEntry lets a live entry that only lacked its cloud fonts recover: the engine's digests and the script's agreed it differed", async () => {
	const recorded = recordedLive(GOOD_SCENE);
	let fontsArrived = false, fetched = 0;
	const worker = liveWorker(() => [fontsArrived ? GOOD_SCENE : STARVED_SCENE]);
	const hooks = {
		async fetchFonts(ids) {
			fetched++;
			assert.deepEqual(ids, [12187365364]);
			fontsArrived = true;
			return true;
		},
	};

	// The run without the fonts, on its own: not the recorded session by both passes, which made one digest
	const starved = await runLive(liveEntry("cloud-font-session"), worker, recorded);
	assert.deepEqual(worker.asks, [true, false]);
	const record = LIVE_MISMATCH.get(starved);
	assert.equal(record.agreed, true, "the engine's digests and this script's say the same of the session");
	assert.equal(record.disagreed, false);
	assert.equal(record.rerunMatched, false);
	assert.equal(record.firstDigest, digestOf(starved));
	assert.notEqual(digestOf(starved), recorded);

	// The entry: its fonts are fetched and the run with them, digested like a first run, is its verdict
	worker.asks.length = 0;
	const outcome = await runEntry(liveEntry("cloud-font-session"), worker, recorded, false, hooks);
	// digested pass, its diagnostic full-scene pass, then the digested pass with the fonts
	assert.deepEqual(worker.asks, [true, false, true]);
	assert.equal(fetched, 1);
	assert.equal(outcome.value, recorded);
	assert.equal(outcome.identical, true, "a run that only lacked its cloud fonts passes once it has them");
	assert.equal(outcome.liveMismatch, null);
	assert.equal(LIVE_MISMATCH.get(outcome.now), undefined);

	// With the fonts there from the start the same entry passes on its first pass
	worker.asks.length = 0;
	const clean = await runEntry(liveEntry("cloud-font-session"), worker, recorded, false, hooks);
	assert.deepEqual(worker.asks, [true]);
	assert.equal(clean.identical, true);
	assert.equal(clean.liveMismatch, null);
	assert.equal(fetched, 1);

	// A family's file arrives first, then its faces: two fetches, each followed by a digested run
	const faceless = { version: 1, nodes: [{ id: 1, text: "family" }], diagnostics: { output: [], missingFontAssets: [777] } };
	let stage = 0;
	const staged = liveWorker(() => [[STARVED_SCENE, faceless, GOOD_SCENE][stage]]);
	const asked = [];
	const twice = await runEntry(liveEntry("family-then-faces"), staged, recorded, false, {
		async fetchFonts(ids) {
			asked.push(ids);
			stage++;
			return true;
		},
	});
	assert.deepEqual(asked, [[12187365364], [777]]);
	assert.deepEqual(staged.asks, [true, false, true, false, true]);
	assert.equal(twice.identical, true);
	assert.equal(twice.liveMismatch, null);

	// Fonts that cannot be fetched: the entry differs, as a session that is not the recorded one
	const unfetched = await runEntry(liveEntry("no-fonts"), liveWorker(() => [STARVED_SCENE]), recorded, false, { fetchFonts: async () => false });
	assert.equal(unfetched.identical, false);
	assert.equal(unfetched.liveMismatch.agreed, true);
	assert.equal(unfetched.liveMismatch.rerunMatched, false);

	// A session that still differs with its fonts differs
	const other = { version: 1, nodes: [{ id: 1, text: "other" }], diagnostics: { output: [] } };
	let fed = false;
	const wrong = await runEntry(liveEntry("still-differs"), liveWorker(() => [fed ? other : STARVED_SCENE]), recorded, false, { fetchFonts: async () => (fed = true) });
	assert.equal(wrong.identical, false);
	assert.notEqual(wrong.value, recorded);

	// A scene entry recovers through its fonts as before
	const starvedScene = { status: "scene", scene: normalizeScene(structuredClone(STARVED_SCENE)) };
	const fedScene = { status: "scene", scene: normalizeScene(structuredClone(GOOD_SCENE)) };
	const scene = await runEntry({ ...liveEntry("scene"), live: false }, null, digest(fedScene), false, {
		run: async () => starvedScene,
		fetchFonts: async () => true,
		rerun: async () => fedScene,
	});
	assert.equal(scene.now, fedScene);
	assert.equal(scene.identical, true);
});

test("runEntry never passes a live entry whose engine digests disagreed with the script's, also when the run with its cloud fonts matches", async () => {
	const recorded = recordedLive(GOOD_SCENE);
	const wrongDigest = "0".repeat(64);
	const entryOf = (name, frames = 1) => ({ ...liveEntry(name), frames });
	const fetching = state => ({
		async fetchFonts() {
			state.fetched++;
			state.fontsArrived = true;
			return true;
		},
	});

	// The engine's digest of the last scene is not this script's while the fonts are missing; with the fonts every
	// digest is right and the session is the recorded one. The first pass's disagreement stays the entry's verdict.
	const lastScene = { fetched: 0, fontsArrived: false };
	const lying = liveWorker(() => [lastScene.fontsArrived ? GOOD_SCENE : STARVED_SCENE], scene => (lastScene.fontsArrived ? digest(normalizeScene(structuredClone(scene))) : wrongDigest));
	const first = await runEntry(entryOf("last-scene-disagreed"), lying, recorded, false, fetching(lastScene));
	assert.deepEqual(lying.asks, [true, false, true]);
	assert.equal(lastScene.fetched, 1);
	assert.equal(first.value, recorded, "the run with the fonts is the recorded output");
	assert.equal(first.identical, false, "a digest disagreement must never become a pass (or a verified entry)");
	assert.equal(first.liveMismatch.disagreed, true);
	assert.equal(first.liveMismatch.agreed, false);
	assert.equal(first.liveMismatch.afterCloudFonts, true);
	assert.equal(first.liveMismatch.rerunMatched, true);
	assert.notEqual(first.liveMismatch.firstDigest, recorded);
	assert.equal(LIVE_MISMATCH.get(first.now), first.liveMismatch);

	// The engine's digest of an earlier scene is not this script's (the last scene's is): the two passes of the
	// run without the fonts are not the same, so neither is taken for what the session is
	const recordedTwo = recordedLive(GOOD_SCENE, 2);
	const earlier = { fetched: 0, fontsArrived: false };
	const skewed = liveWorker(
		() => (earlier.fontsArrived ? [GOOD_SCENE, GOOD_SCENE] : [STARVED_SCENE, STARVED_SCENE]),
		(scene, index) => (!earlier.fontsArrived && index === 0 ? wrongDigest : digest(normalizeScene(structuredClone(scene)))),
	);
	const starved = await runLive(entryOf("earlier-scene-disagreed", 2), skewed, recordedTwo);
	assert.equal(LIVE_MISMATCH.get(starved).disagreed, false, "the last scene's digests are the same");
	assert.equal(LIVE_MISMATCH.get(starved).agreed, false, "the passes made two digests");
	skewed.asks.length = 0;
	const second = await runEntry(entryOf("earlier-scene-disagreed", 2), skewed, recordedTwo, false, fetching(earlier));
	assert.deepEqual(skewed.asks, [true, false, true]);
	assert.equal(second.value, recordedTwo);
	assert.equal(second.identical, false);
	assert.equal(second.liveMismatch.agreed, false);
	assert.equal(second.liveMismatch.afterCloudFonts, true);
	assert.equal(second.liveMismatch.rerunMatched, true);

	// The run without the fonts agreed with itself, but the run with them does not: the engine says it is not the
	// recorded session where its full scenes are. Held to that run, though this script's digest is the recorded one.
	const later = { fetched: 0, fontsArrived: false };
	const lateLie = liveWorker(() => [later.fontsArrived ? GOOD_SCENE : STARVED_SCENE], scene => (later.fontsArrived ? wrongDigest : digest(normalizeScene(structuredClone(scene)))));
	const third = await runEntry(entryOf("fed-run-disagreed"), lateLie, recorded, false, fetching(later));
	// digested pass and its full-scene pass without the fonts, then both again with them
	assert.deepEqual(lateLie.asks, [true, false, true, false]);
	assert.equal(third.identical, false);
	assert.equal(third.liveMismatch.rerunMatched, true);
	assert.equal(third.liveMismatch.disagreed, true);
	assert.notEqual(third.value, recorded, "the engine's digest of the session stays the entry's");

	// The record survives a run with the fonts that is not an answer either
	const flagged = { status: "live", lastScene: normalizeScene(structuredClone(STARVED_SCENE)) };
	LIVE_MISMATCH.set(flagged, { firstDigest: "f".repeat(64), expected: recorded, disagreed: true, rerunMatched: false });
	const timeout = { status: "timeout" };
	assert.equal(await withCloudFonts(liveEntry("x"), flagged, null, recorded, { fetchFonts: async () => true, rerun: async () => timeout }), timeout);
	assert.equal(LIVE_MISMATCH.get(timeout).disagreed, true);
	assert.equal(LIVE_MISMATCH.get(timeout).agreed, false);
	assert.equal(LIVE_MISMATCH.get(timeout).rerunMatched, false);

	// A record whose second pass never ran (`rerunFailed`) is no agreement either
	const unfinished = { status: "live", lastScene: normalizeScene(structuredClone(STARVED_SCENE)) };
	LIVE_MISMATCH.set(unfinished, { firstDigest: "e".repeat(64), expected: recorded, disagreed: false, rerunMatched: false, rerunFailed: "timeout" });
	const fedRun = { status: "live", lastScene: normalizeScene(structuredClone(GOOD_SCENE)) };
	assert.equal(await withCloudFonts(liveEntry("y"), unfinished, null, recorded, { fetchFonts: async () => true, rerun: async () => fedRun }), fedRun);
	assert.equal(LIVE_MISMATCH.get(fedRun).rerunFailed, "timeout");
	assert.equal(LIVE_MISMATCH.get(fedRun).afterCloudFonts, true);
});

test("runScene does not take a digest alone as the answer when --check-digests asked for the scene", async () => {
	const scene = { version: 1, status: "ok", nodes: [{ id: 1 }], diagnostics: { output: [] } };
	const expected = digest({ status: "scene", scene: normalizeScene(structuredClone(scene)) });
	const check = createDigestCheck();
	setDigestCheck(check);
	const asks = [];
	let released = 0;
	try {
		const now = await runScene({ ...liveEntry("digest-only"), corpus: "fixtures", live: false }, {
			digests: true,
			async run(_argv, _env, { digest: askDigest, onLine }) {
				asks.push(askDigest ? askDigest.scene === true : null);
				// (a runner that answers the digest it was asked for, and no scene with it)
				if (askDigest) return { code: 0, digest: expected, release: () => released++ };
				onLine(BATCH_SCENE + JSON.stringify(scene));
				return { code: 0 };
			},
		}, expected);
		assert.deepEqual(asks, [true, null]);
		assert.equal(released, 1);
		assert.deepEqual(now, { status: "scene", scene: normalizeScene(structuredClone(scene)) });
		assert.equal(now.engineDigest, undefined);
		assert.equal(check.equal, 0, "an unchecked digest is not counted as a native comparison");
		assert.deepEqual([...check.fallbacks], [["runner answered a digest without the scene it was asked for", 1]]);
	} finally {
		setDigestCheck(null);
	}
});

test("BatchPool.close and BatchWorker.close report a runner that does not end with code 0", async () => {
	const exiting = code => () => {
		const child = new FakeChild((self, job) => self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 0 })}\n`));
		child.stdin.on("finish", () => {
			child.exitCode = code;
			child.emit("close", code, null);
		});
		return child;
	};
	const failing = new BatchPool({}, 1, { timeoutMs: 2000, spawnCommand: exiting(101) });
	assert.equal((await failing.run(["job"], {}, { inline: true }))?.code, 0);
	assert.deepEqual(await failing.close(1000), { code: 101, signal: null });

	const clean = new BatchPool({}, 1, { timeoutMs: 2000, spawnCommand: exiting(0) });
	assert.equal((await clean.run(["job"], {}, { inline: true }))?.code, 0);
	assert.equal(await clean.close(1000), null);

	const worker = new BatchWorker({ timeoutMs: 2000, spawnCommand: exiting(3) });
	assert.equal((await worker.run(["job"], {}))?.code, 0);
	assert.deepEqual(await worker.close(1000), { code: 3, signal: null });

	// A runner that ignores the end of its input is killed, and that is reported too
	const stuck = new BatchWorker({ timeoutMs: 2000, spawnCommand: () => new FakeChild((self, job) => self.stdout.write(`${BATCH_ANSWER}${JSON.stringify({ id: job.id, code: 0 })}\n`)) });
	assert.equal((await stuck.run(["job"], {}))?.code, 0);
	assert.equal((await stuck.close(50))?.timedOut, true);
});

test("configurePaths supports external read-only --inputs, --out, --recorded, --manifest and normalizes external project and font paths", () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-golden-paths-"));
	const extInputs = path.join(dir, "main-golden");
	const extOut = path.join(dir, "wt-out");
	const extRecorded = path.join(dir, "base-cache");
	const extManifest = path.join(extRecorded, "golden.json");
	try {
		const cfg = configurePaths({ inputs: extInputs, out: extOut, recorded: extRecorded, manifest: extManifest });
		assert.equal(cfg.inputs, path.resolve(extInputs));
		assert.equal(cfg.out, path.resolve(extOut));
		assert.equal(cfg.recorded, path.resolve(extRecorded));
		assert.equal(cfg.manifest, path.resolve(extManifest));
		assert.equal(cfg.project, path.join(path.resolve(extInputs), "project"));
		assert.equal(cfg.fonts, path.join(path.resolve(extInputs), "fonts"));
		assert.ok(cfg.digest && Array.isArray(cfg.digest.folders) && Array.isArray(cfg.digest.literals));
		assert.equal(normalizeText(path.join(cfg.project, "source", "a.story.luau")), "<project>/source/a.story.luau".replaceAll("/", path.sep));
		assert.equal(normalizeText(path.join(cfg.fonts, "studio", "content", "fonts", "Arial.ttf")), "<studio-content>/fonts/Arial.ttf".replace("fonts/", `fonts${path.sep}`));
		assert.equal(normalizeText(path.join(cfg.fonts, "assets", "123.ttf")), "<repo>/.cache/assets/123.ttf");
		// (a compares replay's file under the frozen inputs reads as under the checkout's out/golden, in each spelling)
		const replay = path.join(cfg.inputs, "compares-input", "text-idots", "replay.json");
		const asCheckout = path.join("<repo>", "out", "golden", "compares-input", "text-idots", "replay.json");
		assert.equal(normalizeText(replay), asCheckout);
		assert.equal(normalizeText(replay.split(path.sep).join("/")), asCheckout.split(path.sep).join("/"));
		assert.equal(normalizeText(JSON.stringify(replay)), JSON.stringify(asCheckout));
	} finally {
		configurePaths({});
		fs.rmSync(dir, { recursive: true, force: true });
	}
	const own = configurePaths({});
	assert.equal(normalizeText(path.join(own.inputs, "compares-input", "text-idots", "replay.json")), path.join("<repo>", "out", "golden", "compares-input", "text-idots", "replay.json"));
});

test("golden-base-cache computes deterministic cache keys sensitive to baseId, mode, and frozen inputs", () => {
	const dir = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-golden-cache-key-"));
	try {
		fs.mkdirSync(path.join(dir, "fonts"), { recursive: true });
		fs.writeFileSync(path.join(dir, "frozen.json"), '{"files":1}');
		fs.writeFileSync(path.join(dir, "compares.json"), "[]");
		fs.writeFileSync(path.join(dir, "fonts", "manifest.json"), '{"files":{}}');
		assert.equal(corpusTag({ all: true }), "all");
		assert.equal(corpusTag({ fast: true }), "fast");
		assert.equal(corpusTag({ corpus: "live,fixtures" }), "fixtures,live");

		const k1 = computeCacheKey({ inputs: dir, baseId: "abc12345", mode: "all" });
		const k2 = computeCacheKey({ inputs: dir, baseId: "abc12345", mode: "all" });
		const k3 = computeCacheKey({ inputs: dir, baseId: "def67890", mode: "all" });
		const k4 = computeCacheKey({ inputs: dir, baseId: "abc12345", mode: "fast" });
		assert.equal(k1.digest, k2.digest);
		assert.notEqual(k1.digest, k3.digest);
		assert.notEqual(k1.digest, k4.digest);

		fs.writeFileSync(path.join(dir, "frozen.json"), '{"files":2}');
		const k5 = computeCacheKey({ inputs: dir, baseId: "abc12345", mode: "all" });
		assert.notEqual(k1.digest, k5.digest);
	} finally {
		fs.rmSync(dir, { recursive: true, force: true });
	}
});
