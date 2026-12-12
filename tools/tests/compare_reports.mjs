// An `r-interface compare` report is read only with the engine that drew it, and a capture in the other text state
// than r-interface's text mode is refused (cli/compare.mjs readReport, checkTextState). The offline run draws its
// ViewportFrames for the graphics quality level of the capture (captureQuality, withCaptureQuality).
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { captureQuality, checkTextState, engineIdentity, readReport, withCaptureQuality } from "../../cli/compare.mjs";
import { textSubpixel } from "../../cli/paths.mjs";

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-compare-reports-"));
try {
	const engine = path.join(dir, "engine.exe");
	fs.writeFileSync(engine, "one build");
	const out = path.join(dir, "fixture");
	fs.mkdirSync(out);
	assert.throws(() => readReport(out, engine), /no report/);
	// A report from before reports named their engine
	fs.writeFileSync(path.join(out, "report.json"), JSON.stringify({ pixels: { over2: 521 } }));
	assert.throws(() => readReport(out, engine), /does not say which engine/);
	// This engine's report reads
	const identity = engineIdentity(engine);
	assert.equal(identity.sha256.length, 64);
	fs.writeFileSync(path.join(out, "report.json"), JSON.stringify({ engine: identity, pixels: { over2: 0 } }));
	assert.equal(readReport(out, engine).pixels.over2, 0);
	// The engine rebuilt since: the report is an error, not a number
	fs.writeFileSync(engine, "another build");
	assert.throws(() => readReport(out, engine), /another engine/);

	// Text state: Studio's flag against r-interface's mode
	assert.doesNotThrow(() => checkTextState("false", false));
	assert.doesNotThrow(() => checkTextState("true", true));
	assert.doesNotThrow(() => checkTextState("unknown", false));
	assert.throws(() => checkTextState("true", false), /--text-subpixel on/);
	assert.throws(() => checkTextState("false", true), /--text-subpixel off/);
	// The flag that decides is named: the second one on a build that has it; a value alone is an older capture's first one
	assert.doesNotThrow(() => checkTextState("LegacyTextSubpixelRendering2=true", true));
	assert.throws(() => checkTextState("LegacyTextSubpixelRendering2=true", false), /FFlagLegacyTextSubpixelRendering2 true .*--text-subpixel on/);
	assert.throws(() => checkTextState("LegacyTextSubpixelRendering=false", true), /FFlagLegacyTextSubpixelRendering false .*--text-subpixel off/);
	assert.throws(() => checkTextState("false", true), /FFlagLegacyTextSubpixelRendering false /);
	// The mode: quarter pixels unless R_INTERFACE_TEXT_SUBPIXEL turns it off
	for (const value of ["off", "OFF", "0", "false", " disabled "]) assert.equal(textSubpixel({ R_INTERFACE_TEXT_SUBPIXEL: value }), false, value);
	for (const value of [undefined, "", "on", "1", "true"]) assert.equal(textSubpixel({ R_INTERFACE_TEXT_SUBPIXEL: value }), true, String(value));

	// The capture's quality level: Studio's as it answered around the picture, with a line unless it is the top one
	const studio = (before, after) => captureQuality({ quality: { before, after } });
	assert.deepEqual(studio("21", "21"), { level: 21, known: true, line: null });
	assert.deepEqual(studio("10", "10"), { level: 10, known: true, line: "Studio drew at graphics quality level 10 of 21: ViewportFrames are drawn for level 10 here too, so their edges can differ from a plain render's" });
	// Automatic moved it during the capture: the reading after the picture, and the line says so
	assert.equal(studio("14", "18").level, 18);
	assert.match(studio("14", "18").line, /level 18 of 21, moved from 14 while it was captured/);
	assert.match(studio("17", "21").line, /level 21 of 21, moved from 17/);
	assert.equal(studio(undefined, "12").level, 12);
	assert.equal(studio("12", undefined).level, 12);
	// No level, or none of Roblox's: 21, and the line says why
	for (const [before, after, why] of [[undefined, undefined, /Studio did not answer/], ["0", "0", /Studio answered 0\)/], ["22", "22", /answered 22/], ["10.5", "nil", /answered 10\.5, then nil/], ["-1", "-1", /answered -1/]]) {
		const { level, known, line } = studio(before, after);
		assert.deepEqual([level, known], [21, false], `${before} ${after}`);
		assert.match(line, why);
		assert.match(line, /ViewportFrames are drawn for level 21$/);
	}
	// A capture from before captures recorded it
	assert.match(captureQuality({}).line, /no record of it; --recapture reads it.*level 21$/);
	// The sim's level is the one its session was started with
	const sim = flags => captureQuality({ capture: { backend: "sim", flags } });
	assert.deepEqual(sim({ DFIntDebugFRMQualityLevelOverride: "21" }), { level: 21, known: true, line: null });
	assert.equal(sim({ DFIntDebugFRMQualityLevelOverride: "4" }).level, 4);
	assert.match(sim({ DFIntDebugFRMQualityLevelOverride: "4" }).line, /^the sim drew at graphics quality level 4 of 21/);
	assert.deepEqual([sim({ DFIntDebugFRMQualityLevelOverride: "0" }).level, sim({ DFIntDebugFRMQualityLevelOverride: "0" }).known], [21, false]);
	// The offline run gets it, and the variable is as before afterwards
	const before = process.env.R_INTERFACE_VIEWPORT_QUALITY;
	assert.equal(await withCaptureQuality(10, async () => process.env.R_INTERFACE_VIEWPORT_QUALITY), "10");
	await assert.rejects(withCaptureQuality(10, async () => { throw new Error("no render"); }), /no render/);
	assert.equal(process.env.R_INTERFACE_VIEWPORT_QUALITY, before);
} finally {
	fs.rmSync(dir, { recursive: true, force: true });
}
console.log("compare reports: ok");
