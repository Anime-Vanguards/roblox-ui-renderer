import assert from "node:assert/strict";
import path from "node:path";
import { profileArgsForReplay, relocate } from "../../cli/profile-replay.mjs";

const cwd = path.resolve("original folder");
const copy = path.resolve("saved folder");
const row = root => JSON.stringify({
	cwd: root,
	args: ["--boot-pack", path.join(root, "pack"), "--snapshot", path.join(root, "scene"), cwd + "-other", "relative"],
}) + "\n[4547555876653554386,-31705739460130055]\n";
assert.equal(relocate(row(cwd), cwd, copy), row(copy));
assert.deepEqual(profileArgsForReplay(["replay", "p", "--time"]), ["replay", "p", "--time"]);
assert.throws(() => profileArgsForReplay(["replay", "p", "--app-root", "copy"]), /usage/);
assert.throws(() => profileArgsForReplay(["replay", "p", "--out", "out", "--app-root"]), /usage/);

const saved = process.env.R_INTERFACE_PROFILE_APP_ROOT;
try {
	process.env.R_INTERFACE_PROFILE_APP_ROOT = "0";
	const argv = ["replay", "p", "--app-root", "copy", "--out", "out", "--exe", "other"];
	assert.deepEqual(profileArgsForReplay(argv), argv);
} finally {
	if (saved === undefined) delete process.env.R_INTERFACE_PROFILE_APP_ROOT;
	else process.env.R_INTERFACE_PROFILE_APP_ROOT = saved;
}
