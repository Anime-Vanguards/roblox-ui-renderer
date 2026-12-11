// The CLI's side of assets, which the engine downloads (native/src/download.rs, whose own checks are
// `cargo test --release download::`): `r-interface assets` answers the CLI (offline here, so no request goes
// out) and reports the account and the Open Cloud API key without their secrets; child processes that
// download nothing get no credentials; cli/assets.mjs reads content ids as the engine does (pinned versions
// included). All credentials are synthetic.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { assetKey, assetKeyFromUri, assetKeyUri, isAssetKey, parseAssetUri, withoutCookie } from "../../cli/assets.mjs";
import { ensureEngine } from "../../cli/engine.mjs";

const directory = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-assets-test-"));
const cache = path.join(directory, "assets");
fs.mkdirSync(path.join(cache, "downloaded"), { recursive: true });
const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLttAAAAABJRU5ErkJggg==", "base64");
fs.writeFileSync(path.join(cache, "123.png"), png);
// Version 2 of 123, pinned: its own file, other bytes
const pinnedPng = Buffer.concat([png, Buffer.from("v2")]);
fs.writeFileSync(path.join(cache, "123-v2.png"), pinnedPng);
fs.writeFileSync(path.join(cache, "thumb-AvatarHeadShot-42-150x150-webp.png"), png);
fs.writeFileSync(path.join(cache, "999.rbxmx"), "<roblox><url>rbxassetid://124</url></roblox>");
fs.writeFileSync(path.join(cache, "77.ttf"), Buffer.from([0, 1, 0, 0, 1, 2, 3]));
const local = path.join(directory, "local image.png");
fs.writeFileSync(local, png);
const SECRETS = ["dummy-native-assets", "dummy-broker-token", "dummy-env-cookie", "dummy-file-cookie", "dummy-env-api-key", "dummy-file-api-key"];
const noSecret = (text, what) => {
	for (const secret of SECRETS) assert.ok(!text.includes(secret), `${what} must not contain a credential`);
};

// The engine for `r-interface assets` (R_INTERFACE_BIN, as selftest sets it, else the current build)
const engine = await ensureEngine();

// `r-interface assets` with this environment only (no account variable or file of this machine's) over
// `repo`, a stand-in checkout whose .env a checkout build reads
const home = path.join(directory, "home");
const repo = path.join(directory, "checkout", "renderer");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(repo, { recursive: true });
function assets(args, { env = {}, input = "" } = {}) {
	const clean = withoutCookie(process.env);
	for (const name of Object.keys(clean)) if (/^(?:ROBLOX_BROKER_|R_INTERFACE_COOKIE_ENV$|R_INTERFACE_PROJECT$|R_INTERFACE_STATE_DIR$|R_INTERFACE_CACHE_DIR$|R_INTERFACE_STUDIO)/i.test(name)) delete clean[name];
	const result = spawnSync(engine, ["assets", ...args, "--repo", repo], {
		cwd: directory, encoding: "utf8", windowsHide: true, input, timeout: 60000,
		env: { ...clean, R_INTERFACE_STATE_DIR: directory, USERPROFILE: home, HOME: home, ROBLOX_BROKER_CREDENTIALS: path.join(directory, "absent.json"), R_INTERFACE_COOKIE_ENV: path.join(directory, "absent.env"), R_INTERFACE_PROJECT: path.join(directory, "no-project"), R_INTERFACE_STUDIO_IMAGES: "0", ...env },
	});
	assert.ok(result.status === 0 || result.status === 1, `r-interface assets ${args.join(" ")}: exit ${result.status} ${result.stderr}`);
	noSecret(result.stdout + result.stderr, "r-interface assets' output");
	return result;
}

try {
	// Content ids: the CLI's reader and the engine's (native/src/resolve.rs asset_ref, its cargo test) answer the
	// same table
	const table = JSON.parse(fs.readFileSync(new URL("../../native/tests/fixtures/content-ids.json", import.meta.url), "utf8"));
	const read = uri => {
		const asset = parseAssetUri(uri);
		return asset === null ? "not an asset id" : asset.error ? "loads nothing" : assetKey(asset);
	};
	for (const [uri, key] of table.assets) assert.equal(read(uri), key, JSON.stringify(uri));
	for (const uri of table.loadsNothing) assert.equal(read(uri), "loads nothing", JSON.stringify(uri));
	for (const uri of table.notAssetIds) assert.equal(read(uri), "not an asset id", JSON.stringify(uri));
	assert.deepEqual(parseAssetUri("rbxassetid://88&Version=+03&next=https://example.com/../x"), { id: "88", version: "3" });
	assert.equal(parseAssetUri("RBXASSETID://1").error, "a Roblox client loads nothing for this content id: its scheme is not in lower case");
	assert.deepEqual(["88", "88-v3"].map(assetKeyUri), ["rbxassetid://88", "rbxassetid://88&version=3"]);
	assert.deepEqual(["88", "88-v3"].map(key => assetKeyFromUri(assetKeyUri(key))), ["88", "88-v3"]);
	assert.deepEqual(["88", "88-v3", "88-v", "thumb-Asset-1-150x150-webp", "1234"].map(isAssetKey), [true, true, false, false, true]);

	// The account r-interface reports: which, never its value
	const access = env => JSON.parse(assets(["account", "--json"], { env }).stdout).access;
	assert.equal(access({}), null);
	assert.equal(access({ ROBLOX_ASSET_DELIVERY_COOKIE: "dummy-env-cookie" }), "cookie");
	fs.writeFileSync(path.join(repo, ".env"), "ROBLOSECURITY=dummy-file-cookie\n");
	assert.equal(access({}), "cookie", "a checkout build reads its checkout's .env");
	fs.rmSync(path.join(repo, ".env"));
	const broker = { ROBLOX_BROKER_URL: "https://broker.example", ROBLOX_BROKER_TOKEN: "dummy-broker-token" };
	assert.equal(access({ ...broker, ROBLOX_ASSET_DELIVERY_COOKIE: "dummy-env-cookie" }), "broker", "a broker comes before the cookie");
	assert.equal(access({ ...broker, ROBLOX_BROKER_URL: "http://broker.example", ROBLOX_ASSET_DELIVERY_COOKIE: "dummy-env-cookie" }), null, "a refused broker address does not fall back to the cookie");
	assert.equal(assets(["account"], { env: broker }).stdout.trim(), "broker");

	// The Open Cloud API key: from its variable or the R_INTERFACE_COOKIE_ENV file, asked before the account, and
	// reported without its value; one that can't be a key is not used
	const reply = env => JSON.parse(assets(["account", "--json"], { env }).stdout);
	const account = env => {
		const { access, apiKey } = reply(env);
		return { access, apiKey };
	};
	const API_KEY = "ROBLOX_ASSET_DELIVERY_API_KEY";
	assert.deepEqual(account({}), { access: null, apiKey: false });
	assert.deepEqual(account({ [API_KEY]: "dummy-env-api-key" }), { access: null, apiKey: true });
	const cookieFile = path.join(directory, "cookie.env");
	fs.writeFileSync(cookieFile, ["ROBLOX_ASSET_DELIVERY_COOKIE=dummy-file-cookie", `${API_KEY}="dummy-file-api-key" # the key`, ""].join("\n"));
	assert.deepEqual(account({ R_INTERFACE_COOKIE_ENV: cookieFile }), { access: "cookie", apiKey: true }, "the key beside the cookie in R_INTERFACE_COOKIE_ENV's file");
	assert.equal(assets(["account"], { env: { R_INTERFACE_COOKIE_ENV: cookieFile } }).stdout.trim(), "api key, then cookie");
	assert.equal(assets(["account"], { env: { [API_KEY]: "dummy-env-api-key" } }).stdout.trim(), "api key");
	assert.deepEqual(account({ [API_KEY]: "dummy env api key" }), { access: null, apiKey: false }, "a key with spaces is not used");
	assert.deepEqual(account({ ...broker, [API_KEY]: "dummy-env-api-key" }), { access: "broker", apiKey: true });

	// Where the account comes from, and Roblox Studio's account, which is never read here: only its status while
	// R_OBJECT_STUDIO_COOKIE is anything but 1 (and the selftest's environment never passes the switch on)
	assert.deepEqual(reply({}), { access: null, apiKey: false, source: null, studio: "off (set R_OBJECT_STUDIO_COOKIE=1)" });
	for (const value of ["0", "true", "yes"]) assert.equal(reply({ R_OBJECT_STUDIO_COOKIE: value }).studio, "off (set R_OBJECT_STUDIO_COOKIE=1)", value);
	assert.equal(reply({ ROBLOX_ASSET_DELIVERY_COOKIE: "dummy-env-cookie" }).source, "cookie");
	assert.equal(reply(broker).source, "broker");
	fs.rmSync(cookieFile);

	// Offline resolution, as a render does it: the cache, thumbnails, local files, decals; no request
	const uris = ["rbxassetid://123", "rbxassetid://404", pathToFileURL(local).href, "rbxthumb://type=AvatarHeadShot&id=42&w=150&h=150", "rbxassetid://999"];
	const fetched = assets(["fetch", "--offline", "--json", "--stdin", uris[0]], { env: broker, input: uris.slice(1).join("\n") });
	assert.equal(fetched.status, 1, "some did not resolve");
	const rows = new Map(JSON.parse(fetched.stdout).map(({ uri, ...row }) => [uri, row]));
	assert.deepEqual([...rows.keys()], uris);
	const cached = rows.get("rbxassetid://123");
	assert.deepEqual([path.basename(cached.file), cached.kind, cached.mime, fs.readFileSync(cached.file).equals(png)], ["123.png", "image", "image/png", true]);
	assert.match(rows.get("rbxassetid://404").error, /offline and not cached/);
	assert.equal(path.resolve(rows.get(uris[2]).file), path.resolve(local));
	assert.equal(path.basename(rows.get(uris[3]).file), "thumb-AvatarHeadShot-42-150x150-webp.png", "cached thumbnails work offline");
	assert.match(rows.get("rbxassetid://999").error, /offline/, "nested decal images preserve offline mode");
	const fonts = assets(["fetch", "--offline", "--fonts", "--json", "77", "78"]);
	assert.deepEqual(JSON.parse(fonts.stdout).map(row => row.kind ?? "error"), ["font", "error"]);
	assert.ok(fs.readFileSync(path.join(cache, "fonts.json"), "utf8").includes("77.ttf"), "a cached font is listed in fonts.json");
	assert.match(assets(["fetch", "--offline", "rbxassetid://123"]).stdout, /^rbxassetid:\/\/123\t.*123\.png\r?\n$/);
	// A pinned version is its own file; a spelling a Roblox client loads nothing for says so
	const versions = ["rbxassetid://123&version=2", "rbxassetid://123&Version=02&x=y", "rbxassetid://123&version=0", "rbxassetid://123&version=3", "rbxassetid://123?version=2", "RBXASSETID://123"];
	const pinned = new Map(JSON.parse(assets(["fetch", "--offline", "--json", ...versions]).stdout).map(({ uri, ...row }) => [uri, row]));
	assert.deepEqual(versions.map(uri => (pinned.get(uri).file ? path.basename(pinned.get(uri).file) : pinned.get(uri).error)), [
		"123-v2.png",
		"123-v2.png",
		"123.png",
		"offline and not cached",
		"a Roblox client loads nothing for this content id: a ? follows its id",
		"a Roblox client loads nothing for this content id: its scheme is not in lower case",
	]);
	assert.ok(fs.readFileSync(pinned.get(versions[0]).file).equals(pinnedPng));

	// Child processes that download nothing get neither the cookie, the token nor the API key
	assert.deepEqual(withoutCookie({ ROBLOX_BROKER_TOKEN: "a", Roblox_Broker_Token: "b", ROBLOSECURITY: "c", ROBLOX_ASSET_DELIVERY_API_KEY: "d", roblox_asset_delivery_api_key: "e", R_OBJECT_STUDIO_COOKIE: "1", r_object_studio_cookie: "1", ROBLOX_BROKER_URL: "https://env.example", PATH: "kept" }), { ROBLOX_BROKER_URL: "https://env.example", PATH: "kept" });
	console.log("Native assets: content ids read alike in the CLI and the engine; r-interface assets reports the account and the API key without them and resolves offline (cache, pinned versions, thumbnails, files, decals, fonts) without a request; child environments carry no credential.");
} finally {
	assert.equal(path.dirname(path.resolve(directory)), path.resolve(os.tmpdir()));
	assert.ok(path.basename(directory).startsWith("r-interface-assets-test-"));
	fs.rmSync(directory, { recursive: true, force: true });
}
