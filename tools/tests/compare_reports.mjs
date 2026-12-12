// An `r-interface compare` report is read only with the engine that drew it, and a capture in the other text state
// than r-interface's text mode is refused (cli/compare.mjs readReport, checkTextState).
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { checkTextState, engineIdentity, readReport } from "../../cli/compare.mjs";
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
} finally {
	fs.rmSync(dir, { recursive: true, force: true });
}
console.log("compare reports: ok");
