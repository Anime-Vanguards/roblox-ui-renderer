// The service token (native/src/serve/token.rs): what keeps other programs and user accounts on this machine from
// driving r-interface's local services, whose jobs read and write files as the account that started them.
//
// A request carries `X-R-Interface-Token: <proof>`, the hex HMAC-SHA256 of "<port>/<nonce>" keyed with the token file's text,
// where the nonce is the service's own (the sim service's record has it; any service names it in the 403 that refuses
// a request without a good proof). The token itself is never sent, and a proof is good for that one service only.
//
//   proof(token, port, nonce)   the X-R-Interface-Token value
//   readToken(dir)              the token in <dir>/service.token, or null
//   freshToken(dir)             a new token in <dir>/service.token, readable by this account alone (the sim service's)
//   sameProof(given, expected)  compared in constant time

import fs from "node:fs";
import path from "node:path";
import { createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { spawnSync } from "node:child_process";

export const HEADER = "x-r-interface-token";
export const FILE = "service.token";

export function proof(token, port, nonce) {
	return createHmac("sha256", token).update(`${port}/${nonce}`).digest("hex");
}

export function readToken(dir) {
	try {
		const token = fs.readFileSync(path.join(dir, FILE), "utf8").trim();
		return /^[0-9a-f]{64}$/i.test(token) ? token.toLowerCase() : null;
	} catch {
		return null;
	}
}

export function sameProof(given, expected) {
	if (typeof given !== "string" || given.length !== expected.length) return false;
	return timingSafeEqual(Buffer.from(given), Buffer.from(expected));
}

// This account's SID (Windows)
function userSid() {
	const whoami = path.join(process.env.SystemRoot || "C:\\Windows", "System32", "whoami.exe");
	const result = spawnSync(whoami, ["/user", "/fo", "csv", "/nh"], { encoding: "utf8", windowsHide: true });
	const sid = (result.stdout || "").trim().split(",").pop()?.replace(/"/g, "");
	if (result.status !== 0 || !/^S-1-[0-9-]+$/.test(sid || "")) throw new Error(`whoami /user: ${(result.stderr || result.stdout || "").trim()}`);
	return sid;
}

// Makes `file` this account's alone: on Windows its inherited access entries go and this account's is the only one
function ownerOnly(file) {
	if (process.platform !== "win32") return;
	const icacls = path.join(process.env.SystemRoot || "C:\\Windows", "System32", "icacls.exe");
	const result = spawnSync(icacls, [file, "/inheritance:r", "/grant:r", `*${userSid()}:F`], { encoding: "utf8", windowsHide: true });
	if (result.status !== 0) throw new Error(`icacls ${file}: ${(result.stderr || result.stdout || "").trim()}`);
}

// Makes `dir` this account's alone where the system has modes (0700); one another account owns is refused
function privateDir(dir) {
	fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
	if (process.platform === "win32") return;
	const stat = fs.statSync(dir);
	if (stat.uid !== process.getuid()) throw new Error(`${dir} belongs to another account`);
	if (stat.mode & 0o077) fs.chmodSync(dir, 0o700);
}

// A new token in <dir>/service.token, readable by this account alone, in place of any there: the file is made empty,
// made this account's, then written and moved into place, so no other account ever reads a token from it
export function freshToken(dir) {
	privateDir(dir);
	const token = randomBytes(32).toString("hex");
	const temporary = path.join(dir, `${FILE}.${process.pid}-${randomBytes(4).toString("hex")}.tmp`);
	const handle = fs.openSync(temporary, "wx", 0o600);
	try {
		ownerOnly(temporary);
		fs.writeSync(handle, `${token}\n`);
		fs.fsyncSync(handle);
	} catch (error) {
		fs.closeSync(handle);
		fs.rmSync(temporary, { force: true });
		throw error;
	}
	fs.closeSync(handle);
	fs.renameSync(temporary, path.join(dir, FILE));
	return token;
}
