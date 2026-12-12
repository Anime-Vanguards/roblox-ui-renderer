// Client of the render service (`r-interface serve`, native/src/serve.rs): a warm process with the GPU
// device, the glyph rasterizer and standby VMs (engine + project loaded), so a render costs only the
// story's own work. Started (detached) on first use; it exits 30 s after its last render.
//
//   const client = await import("<renderer>/cli/client.mjs");
//   await client.render({ story, project, out, ... }, { env })   → { summary } | { error }
//   await client.sequence({ story, project, out, from, to, fps, crop, ... }, { env }) → { summary } | { error }
//   await client.stories(project, { env })                       → [{ file, place, key, slug }] | null
//   await client.stop({ env })
//
// `env` is the environment a newly started service gets (R_INTERFACE_PROJECT, R_INTERFACE_COOKIE_ENV, R_INTERFACE_STATE_DIR...).
// render() always answers: without a usable service it renders in a process of its own (the same files
// and pixels). stories() answers null without a service (callers then run `r-interface stories`).
//
// One service per renderer checkout and state dir (cli/paths.mjs): its port is derived from both
// (servicePorts: 4180-4579, a few candidates in case one is taken), and a service is used only when
// its /health names the same root and state dir, so two checkouts never share code or caches. A service
// of another engine build, or started with other Node code (cli/studio-images.mjs and cli/assets.mjs,
// which read images from Studio), is replaced. R_INTERFACE_SERVE_PORT=<port> pins the port. R_INTERFACE_ISOLATED=1 /
// R_INTERFACE_NO_SERVICE=1 (in `env` or this process; `--isolated` / `--no-service`) turn it off.
//
// Every request carries the proof of this account's token (cli/service-token.mjs; the token is
// <state dir>/services/service.token, made by the service): the proof is made for the service's nonce, which the
// first request to a port learns from the service's refusal, so whatever else listens on a port learns nothing it
// could use.

import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { serviceDisabled, stateDir } from "./paths.mjs";
import { ensureEngine, findEngine } from "./engine.mjs";
import { HEADER, proof, readToken } from "./service-token.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const BASE_PORT = 4180;
const PORT_SPAN = 400;
const CANDIDATES = 4;

// Environment variables the engine reads (native/src/serve.rs ENGINE_ENV): a render whose values
// differ from the service's runs in a process of its own unless they are request-scoped below.
export const ENGINE_ENV = ["R_INTERFACE_CAMERA", "R_INTERFACE_CLOCK", "R_INTERFACE_ENGINE_DUMP", "R_INTERFACE_ENGINE_TIMINGS", "R_INTERFACE_EPOCH", "R_INTERFACE_FONT_ROOT", "R_INTERFACE_HINTED_MAX_SIZE", "R_INTERFACE_LAYOUT_STATS", "R_INTERFACE_LUAU_PROFILE",
	"R_INTERFACE_ASSET_MB", "R_INTERFACE_ORDER", "R_INTERFACE_PLACE_ID", "R_INTERFACE_PLAYER", "R_INTERFACE_PLAYER_DISPLAY", "R_INTERFACE_PLAYER_ID", "R_INTERFACE_PROFILE_CALLBACKS", "R_INTERFACE_REAL_CLOCK", "R_INTERFACE_ROBLOX_CONTENT",
	"R_INTERFACE_ROTATION_CLIPPING", "R_INTERFACE_TEXT_SUBPIXEL", "R_INTERFACE_VERBOSE", "R_INTERFACE_VIEWPORT_QUALITY"];

// Variables serve.rs applies per request when unset in the service process: stripped from the
// detached service's own env so a one-off request (e.g. R_INTERFACE_PLAYER_DISPLAY) never locks out later
// requests with the default environment.
const REQUEST_SCOPED_ENV = ["R_INTERFACE_CLOCK", "R_INTERFACE_LAYOUT_STATS", "R_INTERFACE_ORDER", "R_INTERFACE_PLAYER", "R_INTERFACE_PLAYER_DISPLAY", "R_INTERFACE_PLAYER_ID", "R_INTERFACE_ROTATION_CLIPPING", "R_INTERFACE_VERBOSE", "R_INTERFACE_VIEWPORT_QUALITY"];

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

const normalize = dir => {
	const resolved = path.resolve(String(dir));
	return process.platform === "win32" ? resolved.toLowerCase() : resolved;
};
const sameDir = (a, b) => normalize(a) === normalize(b);

// The ports this checkout's service may use with `env`'s state dir, in order
export function servicePorts(env = process.env) {
	const explicit = Number(env.R_INTERFACE_SERVE_PORT);
	if (explicit) return [explicit];
	const hash = Number.parseInt(createHash("sha256").update(`${normalize(ROOT)}\0${normalize(stateDir(env))}`).digest("hex").slice(0, 8), 16);
	return Array.from({ length: CANDIDATES }, (_, i) => BASE_PORT + ((hash + i * 97) % PORT_SPAN));
}

// The Node code the service runs (its Studio image reads): a service started with other code is replaced
function codeStamp() {
	return createHash("sha256").update(["assets.mjs", "studio-images.mjs", "paths.mjs"].map(name => {
		try {
			const stat = fs.statSync(path.join(ROOT, "cli", name));
			return `${name}:${stat.size}:${stat.mtimeMs}`;
		} catch {
			return `${name}:-`;
		}
	}).join("|")).digest("hex").slice(0, 12);
}

// Whether a service's answer (every JSON answer carries root and stateDir) is this checkout's with env's state dir
export function ownsService(json, env = process.env) {
	return !!json && typeof json.root === "string" && sameDir(json.root, ROOT)
		&& typeof json.stateDir === "string" && sameDir(json.stateDir, stateDir(env));
}

// Whether the service runs the current engine build and asset helper code
function current(json) {
	const engine = findEngine();
	return json.service === "r-interface-serve" && typeof json.executable === "string" && !!engine && sameDir(json.executable, engine) && json.code === codeStamp();
}

// The nonce each port's service named when it refused a request: what a request's proof is made for
const nonces = new Map();

// The proof header of a request to the service on `port`, once its nonce is known and env's state dir has a token
function proofHeader(port, env) {
	const nonce = nonces.get(port);
	const token = nonce ? readToken(path.join(stateDir(env), "services")) : null;
	return token ? { [HEADER]: proof(token, port, nonce) } : {};
}

// A request to the service on `port`: { status, json }. A service that refuses it for want of a proof names its nonce,
// and the request is sent once more with the proof for that one
async function call(port, method, route, body, timeoutMs, env = process.env) {
	let response = await send(port, method, route, body, timeoutMs, env);
	const named = response.status === 403 && response.json && typeof response.json.nonce === "string" ? response.json.nonce : null;
	if (named && named !== nonces.get(port)) {
		nonces.set(port, named);
		response = await send(port, method, route, body, timeoutMs, env);
	}
	return response;
}

function send(port, method, route, body, timeoutMs, env) {
	return new Promise((resolve, reject) => {
		const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
		const headers = { "x-r-interface": "1", ...proofHeader(port, env) };
		if (data) {
			headers["content-type"] = "application/json";
			headers["content-length"] = data.length;
		}
		const request = http.request({ host: "127.0.0.1", port, method, path: route, headers, agent: false, timeout: timeoutMs }, response => {
			const chunks = [];
			response.on("data", chunk => chunks.push(chunk));
			response.on("end", () => {
				let json = null;
				try {
					json = JSON.parse(Buffer.concat(chunks).toString("utf8"));
				} catch {
					json = null;
				}
				resolve({ status: response.statusCode, json });
			});
			response.on("error", reject);
		});
		request.on("timeout", () => request.destroy(Object.assign(new Error("request timed out"), { code: "ETIMEDOUT" })));
		request.on("error", reject);
		request.end(data || undefined);
	});
}

// What answers on `port`: { free: true } when nothing listens, else { json } (null for a non-service, and for a
// service this account cannot prove its token to)
export async function probe(port, timeoutMs = 2000, env = process.env) {
	try {
		const response = await call(port, "GET", "/health", undefined, timeoutMs, env);
		return { json: response.json && typeof response.json.root === "string" ? response.json : null, status: response.status };
	} catch (error) {
		return error.code === "ECONNREFUSED" ? { free: true } : { json: null };
	}
}

// Starts a detached service on `port` and waits until it answers
async function start(env, port, timeoutMs = 30000) {
	const engine = await ensureEngine();
	const serveEnv = { ...env };
	for (const name of REQUEST_SCOPED_ENV) delete serveEnv[name];
	const child = spawn(engine, ["serve", "--repo", ROOT, "--port", String(port), "--code", codeStamp()], {
		cwd: ROOT, env: serveEnv, detached: true, stdio: "ignore", windowsHide: true,
	});
	child.on("error", () => {});
	child.unref();
	const deadline = Date.now() + timeoutMs;
	while (Date.now() < deadline) {
		await sleep(20);
		const found = await probe(port, 2000, env);
		if (found.json && found.json.service === "r-interface-serve") {
			return ownsService(found.json, env);
		}
		// It exits at once when the port is taken; whoever holds it did not answer as a service
		if (child.exitCode !== null) {
			return false;
		}
	}
	return false;
}

// Waits until a service that is shutting down has let go of the port
async function closed(port, timeoutMs = 5000) {
	const deadline = Date.now() + timeoutMs;
	while (Date.now() < deadline) {
		if ((await probe(port, 1000)).free) {
			return;
		}
		await sleep(20);
	}
}

const located = new Map();
const warned = new Set();

function notice(key, message) {
	if (!warned.has(key)) {
		warned.add(key);
		process.stderr.write(`r-interface: ${message}\n`);
	}
}

// The port of this checkout's current service for env's state dir, starting one when none runs (and
// replacing one of another engine build or helper code); null when every candidate port is taken by
// something else or the service does not start
async function locate(env, { startIfMissing = true } = {}) {
	const key = normalize(stateDir(env));
	const ports = servicePorts(env);
	const known = located.get(key);
	const order = known ? [known, ...ports.filter(port => port !== known)] : ports;
	const foreign = [];
	for (const port of order) {
		let found = await probe(port, 2000, env);
		if (!found.free && ownsService(found.json, env) && !current(found.json)) {
			if (!startIfMissing) return port;
			// Another engine build or helper code (or the retired Node service): replaced
			await call(port, "POST", "/shutdown", {}, 5000, env).catch(() => {});
			await closed(port);
			found = await probe(port, 2000, env);
		}
		if (found.free) {
			if (!startIfMissing) continue;
			if (await start(env, port)) {
				located.set(key, port);
				return port;
			}
			foreign.push(`${port} (did not start)`);
			continue;
		}
		if (ownsService(found.json, env)) {
			located.set(key, port);
			return port;
		}
		foreign.push(found.json ? `${port} (${found.json.root}, state ${found.json.stateDir || "<renderer>/.cache"})` : `${port} (another program)`);
	}
	located.delete(key);
	if (startIfMissing && foreign.length) {
		notice(`busy:${key}`, `no render service for ${ROOT} (state ${stateDir(env)}): port ${foreign.join(", ")}; running without it`);
	}
	return null;
}

export async function request(method, route, body, { env = process.env, timeoutMs = 600000 } = {}) {
	if (serviceDisabled(env)) return null;
	let port = await locate(env);
	for (let attempt = 0; port !== null && attempt < 2; attempt++) {
		let response;
		try {
			response = await call(port, method, route, body, timeoutMs, env);
		} catch (error) {
			if (attempt || (error.code !== "ECONNREFUSED" && error.code !== "ECONNRESET")) {
				return null;
			}
			// It exited between the check and the request (idle): start again
			port = await locate(env);
			continue;
		}
		return ownsService(response.json, env) ? response : null;
	}
	return null;
}

// The values of the engine's environment variables in `env` (unset or empty ones left out)
function engineEnv(env) {
	return Object.fromEntries(ENGINE_ENV.filter(name => env[name]).map(name => [name, String(env[name])]));
}

// One `r-interface render` in the service (cli/r-interface.mjs render): its result, or null when the service
// cannot be used for it (disabled, not started, another engine environment, a failure: the caller
// then renders in a process of its own)
export async function renderInService(argv, out, { png = true, offline = false, placeholders = false } = {}, { env = process.env } = {}) {
	const response = await request("POST", "/render", { argv, out, png, offline, placeholders, env: engineEnv(env) }, { env });
	if (!response) return null;
	if (response.status !== 200) {
		if (!response.json.envMismatch) notice(`failed:${response.json.error}`, `the render service failed (${String(response.json.error).split("\n")[0]}); rendering without it`);
		return null;
	}
	return response.json.result;
}

// One `r-interface sequence` in the service (cli/r-interface.mjs sequence): its result, or null when the service
// cannot be used for it (the caller then runs one in a process of its own)
export async function sequenceInService(argv, out, sequence, { offline = false } = {}, { env = process.env } = {}) {
	const response = await request("POST", "/sequence", { argv, out, offline, sequence, env: engineEnv(env) }, { env });
	if (!response) return null;
	if (response.status !== 200) {
		if (!response.json.envMismatch) notice(`failed:${response.json.error}`, `the render service failed (${String(response.json.error).split("\n")[0]}); capturing without it`);
		return null;
	}
	return response.json.result;
}

const PATH_KEYS = ["story", "module", "model", "fixture", "scene", "out", "snapshot-dir"];
const INLINE = { actions: "[", controls: "{" };

// Paths resolved against the caller's working directory
function absolute(args) {
	const result = { ...args };
	for (const key of PATH_KEYS) {
		if (typeof result[key] === "string") {
			result[key] = path.resolve(result[key]);
		}
	}
	for (const [key, inline] of Object.entries(INLINE)) {
		if (typeof result[key] === "string" && !result[key].trim().startsWith(inline)) {
			result[key] = path.resolve(result[key]);
		}
	}
	return result;
}

// `r-interface render` with the same options, as an object, through the service when it can be used
export async function render(args, { env = process.env } = {}) {
	const { render: renderStory } = await import("./r-interface.mjs");
	try {
		return { summary: await renderStory(absolute(args), { service: true, env }) };
	} catch (error) {
		return { error: String((error && error.message) || error) };
	}
}

// `r-interface sequence` with the same options, as an object, through the service when it can be used
export async function sequence(args, { env = process.env } = {}) {
	const { sequence: runSequence } = await import("./r-interface.mjs");
	try {
		return { summary: await runSequence(absolute(args), { service: true, env }) };
	} catch (error) {
		return { error: String((error && error.message) || error) };
	}
}

// `r-interface stories --place all` through the service
export async function stories(project, options = {}) {
	const response = await request("GET", `/stories?project=${encodeURIComponent(path.resolve(project))}`, undefined, options);
	return response && response.status === 200 ? response.json.stories : null;
}

// { port, pid, root, stateDir, code, executable, renders } of this checkout's running service for env's state dir, or null
export async function status({ env = process.env } = {}) {
	if (serviceDisabled(env)) return null;
	const port = await locate(env, { startIfMissing: false });
	if (port === null) return null;
	const found = await probe(port, 2000, env);
	return found.json ? { port, ...found.json } : null;
}

// Stops this checkout's service for env's state dir (never another checkout's)
export async function stop({ env = process.env } = {}) {
	if (serviceDisabled(env)) return;
	const port = await locate(env, { startIfMissing: false });
	if (port === null) return;
	try {
		await call(port, "POST", "/shutdown", {}, 5000, env);
	} catch {
		// not running
	}
}
