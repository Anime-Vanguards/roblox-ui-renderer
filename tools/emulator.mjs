// The engine r-interface builds against: r-engine (https://github.com/Anime-Vanguards/r-engine), a cargo git
// dependency pinned to a commit in native/Cargo.toml (the crate, its profile viewer and, under [patch.crates-io], its
// vendored Luau VM and mlua-sys: all at the same commit). docs/how-it-works.md "The engine: r-engine".
//
//   node tools/emulator.mjs status          the pinned commit, the link (if any), the checkout beside this one
//   node tools/emulator.mjs link [<dir>]    build against a local checkout (default ../r-engine):
//                                           edits there rebuild r-interface like edits here (co-development)
//   node tools/emulator.mjs unlink          back to the pinned commit (Cargo.lock restored to it)
//   node tools/emulator.mjs pin [<commit>] [--url <git url>]
//                                           pin another commit (default: the local checkout's HEAD, which must
//                                           be pushed); updates Cargo.toml and Cargo.lock, and moves r-interface's own
//                                           r-object-archive entry to the reader that engine reads archives with.
//                                           --url: the engine's repository moved (a rename): every entry on its old
//                                           URL takes the new one, and the package names the checkout's manifests
//                                           give at that commit
//
// The manifest's dependencies are named `r-engine`, `r-engine-profile-view` and `r-object-archive`; each may name its
// package (`package = "..."`) when the repository's crate is called something else. Pins, links and the lock follow the
// package names. A link is an untracked cargo config, <checkout>/.cargo/config.toml, patching the git dependency with
// the local path; plain cargo commands in native/ use it too. While linked, Cargo.lock names the
// emulator as a path package (cargo rewrites it): unlink or pin puts it back. The Luau VM stays the
// pinned commit's even when linked: a VM change (the emulator's vendor/) needs a pushed commit and a pin.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isMain } from "../cli/entry.mjs";

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const EMULATOR_URL = "https://github.com/Anime-Vanguards/r-engine";
const LINK_FILE = path.join(ROOT, ".cargo", "config.toml");
const MANIFEST = path.join(ROOT, "native", "Cargo.toml");
const LOCK = path.join(ROOT, "native", "Cargo.lock");
const SIBLING = path.resolve(ROOT, "..", "r-engine");
// The manifest's names for the engine, its profile viewer and the archive reader
const ENGINE = "r-engine";
const VIEWER = "r-engine-profile-view";
const ARCHIVE = "r-object-archive";

// A dependency line of `manifest` (`<key> = { ... }`): the line, its git URL and commit, and the package it names
// (`package = "..."`, else the key); null when the manifest has none
export function dependency(manifest, key) {
	const line = new RegExp(`^${key}\\s*=\\s*\\{[^\\r\\n]*\\}`, "m").exec(manifest)?.[0];
	if (!line) return null;
	const field = name => new RegExp(`(?:\\{|,)\\s*${name}\\s*=\\s*"([^"]*)"`).exec(line)?.[1];
	return { line, url: field("git"), rev: field("rev"), package: field("package") ?? key };
}

// `line` with `package = "<name>"` set (first, before `git`), or dropped when the package is the key's own name
function withPackage(line, key, name) {
	const bare = line.replace(/\{\s*package\s*=\s*"[^"]*",\s*/, "{ ").replace(/,\s*package\s*=\s*"[^"]*"/, "");
	return name === key ? bare : bare.replace(/\{\s*/, `{ package = "${name}", `);
}

// The engine's git URL as native/Cargo.toml names it: EMULATOR_URL, or another URL a fork or
// mirror of the engine uses. Pins and links follow the manifest, so they keep working if it moves.
export function emulatorUrl() {
	return dependency(fs.readFileSync(MANIFEST, "utf8"), ENGINE)?.url ?? EMULATOR_URL;
}

// The linked checkout (absolute), or null when r-interface builds the pinned commit: the link file's first path entry,
// the engine's (link() writes it first, keyed by the engine's package name)
export function emulatorLink() {
	let text;
	try {
		text = fs.readFileSync(LINK_FILE, "utf8");
	} catch {
		return null;
	}
	const match = /^[\w-]+\s*=\s*\{\s*path\s*=\s*"([^"]+)"/m.exec(text);
	return match ? path.resolve(ROOT, match[1]) : null;
}

// The files of a linked checkout a build depends on (repo-relative, forward slashes): the crate's
// sources, data and manifest, and the vendored Lune crates it compiles from its own tree
export function emulatorSourceFiles(dir = emulatorLink()) {
	if (!dir) return [];
	const list = [];
	const walk = (relative) => {
		const full = path.join(dir, relative);
		const stat = fs.statSync(full, { throwIfNoEntry: false });
		if (!stat) return;
		if (stat.isDirectory()) {
			for (const name of fs.readdirSync(full).sort()) walk(path.join(relative, name));
		} else {
			list.push(relative.replaceAll("\\", "/"));
		}
	};
	for (const entry of ["Cargo.toml", "src", "data", "vendor/lune-roblox", "vendor/lune-utils"]) walk(entry);
	return list;
}

// The commit native/Cargo.toml pins (both entries must agree)
export function pinnedCommit() {
	const text = fs.readFileSync(MANIFEST, "utf8");
	const pin = new RegExp(`git = "${emulatorUrl().replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}", rev = "([0-9a-f]+)"`, "g");
	const revs = [...text.matchAll(pin)].map(match => match[1]);
	if (!revs.length) throw new Error("native/Cargo.toml pins no r-engine commit");
	if (new Set(revs).size !== 1) throw new Error(`native/Cargo.toml pins two engine commits: ${[...new Set(revs)].join(", ")}`);
	return revs[0];
}

function git(dir, ...args) {
	const result = spawnSync("git", ["-C", dir, ...args], { encoding: "utf8" });
	return result.status === 0 ? result.stdout.trim() : null;
}

function cargo(...args) {
	const result = spawnSync("cargo", args, { cwd: path.join(ROOT, "native"), encoding: "utf8", stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || "8" } });
	if (result.status !== 0) throw new Error(`cargo ${args.join(" ")} failed:\n${result.stderr.slice(-2000)}`);
}

// Cargo.lock re-resolved for the current manifest and link (fetches the pinned commit when needed)
function settleLock() {
	cargo("metadata", "--format-version", "1");
	const changed = git(ROOT, "diff", "--stat", "--", "native/Cargo.lock");
	return changed ? `Cargo.lock: ${changed.split("\n").pop().trim()}` : "Cargo.lock unchanged";
}

// A Cargo.lock's packages: name, version, source and dependencies as the lock writes them ("name", "name version" or
// "name version (source)", the more where the lock holds more than one package of the name)
function lockPackages(lock) {
	return lock.split(/^\[\[package\]\][ \t]*\r?$/m).slice(1).map(block => {
		const field = name => new RegExp(`^${name} = "([^"]*)"`, "m").exec(block)?.[1];
		const list = /^dependencies = \[([\s\S]*?)^\]/m.exec(block);
		return { name: field("name"), version: field("version"), source: field("source"), dependencies: list ? [...list[1].matchAll(/"([^"]+)"/g)].map(match => match[1]) : [] };
	});
}

// The archive reader the engine's package depends on in `lock` (its package name, git URL and commit); null when it
// depends on none. The engine's package is the one the manifest's r-engine entry names; its reader is the dependency
// named as the manifest's r-object-archive entry names its package, or r-object-archive (an engine that moved to the
// renamed reader while the manifest still names the old one).
function engineArchive(lock, manifest) {
	const packages = lockPackages(lock);
	const enginePackage = dependency(manifest, ENGINE)?.package ?? ENGINE;
	const names = new Set([dependency(manifest, ARCHIVE)?.package ?? ARCHIVE, ARCHIVE]);
	const engine = packages.find(entry => entry.name === enginePackage);
	const wanted = engine?.dependencies.map(name => /^(\S+)(?: (\S+))?(?: \((.+)\))?$/.exec(name)).find(match => match && names.has(match[1]));
	if (!wanted) return null;
	const [named, name, version, source] = wanted;
	const readers = packages.filter(entry => entry.name === name && (!version || entry.version === version) && (!source || entry.source === source));
	if (readers.length !== 1) throw new Error(`Cargo.lock: the engine's dependency "${named}" matches ${readers.length} ${name} packages`);
	const where = /^git\+([^?#]+)\?(?:[^#]*&)?rev=([0-9a-f]+)/.exec(readers[0].source ?? "");
	return where ? { package: name, url: where[1], rev: where[2] } : null;
}

// The engine reads Roblox archives (.rbx) through r-object-archive at a commit of its own, and r-interface depends on
// the same crate itself (native/src/resolve.rs). The two stay one reader, so both read an archive the same way and cargo
// builds it once. When a pin moves the engine to one that reads with another commit (or another repository, or a
// renamed package), the settled lock names the engine's reader in the engine package's dependencies (beside the
// manifest's; the renderer `r-interface play` draws with brings the reader at its own commit too, which is neither). This
// is the manifest with its entry at the engine's reader, and both commits; null when they agree already, or the
// manifest or the engine has no such dependency.
export function archiveReaderWithEngine(manifest, lock) {
	const own = dependency(manifest, ARCHIVE);
	if (!own?.rev) return null;
	const engine = engineArchive(lock, manifest);
	if (!engine || (engine.rev === own.rev && engine.url === own.url && engine.package === own.package)) return null;
	const line = withPackage(own.line.replace(`git = "${own.url}"`, `git = "${engine.url}"`).replace(`rev = "${own.rev}"`, `rev = "${engine.rev}"`), ARCHIVE, engine.package);
	return { manifest: manifest.replace(own.line, line), from: own.rev, to: engine.rev };
}

// `manifest` with every entry on the engine's repository `from` moved to `to` (the engine, its profile viewer and the
// Luau VM crates under [patch.crates-io]), and the engine's and the viewer's package names set to `packages`
// ({ [key]: package name }, from the new commit's manifests): a package named as its key drops `package = ...`
export function movedRepository(manifest, from, to, packages = {}) {
	let text = manifest.replaceAll(`git = "${from}"`, `git = "${to}"`);
	for (const [key, name] of Object.entries(packages)) {
		const entry = dependency(text, key);
		if (entry && name) text = text.replace(entry.line, withPackage(entry.line, key, name));
	}
	return text;
}

// The package name of the manifest at `file` in `checkout` at `rev` (null when there is none)
function packageAt(checkout, rev, file) {
	const text = git(checkout, "show", `${rev}:${file}`);
	return text ? /^\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m.exec(text)?.[1] ?? null : null;
}

// Whether full hash `rev` is a commit on a branch of the engine's repository: asked of `checkout` (the linked checkout or
// the one beside this one, when there is one) after a fetch, else of `url` by fetching that one commit alone into a scratch
// repository. A pin takes nothing else, so a mistyped hash is refused before anything is written.
export function engineHasCommit(rev, { checkout = [emulatorLink(), SIBLING].find(dir => dir && fs.existsSync(path.join(dir, ".git"))), url = emulatorUrl() } = {}) {
	if (checkout) {
		git(checkout, "fetch", "-q", "origin");
		return Boolean((git(checkout, "branch", "-r", "--contains", rev) || "").trim());
	}
	const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "r-interface-pin-"));
	try {
		return git(scratch, "init", "-q") !== null && git(scratch, "fetch", "-q", "--depth=1", "--filter=tree:0", url, rev) !== null;
	} finally {
		fs.rmSync(scratch, { recursive: true, force: true });
	}
}

function describeCheckout(dir) {
	const head = git(dir, "log", "-1", "--format=%h %cs %s");
	if (!head) return `${dir}: not a git checkout`;
	const dirty = (git(dir, "status", "--porcelain") || "").split("\n").filter(Boolean).length;
	return `${dir} at ${head}${dirty ? ` (${dirty} changed files)` : ""}`;
}

function status() {
	const pinned = pinnedCommit();
	console.log(`pinned   ${pinned.slice(0, 12)} (native/Cargo.toml)`);
	const link = emulatorLink();
	console.log(`link     ${link ? `${describeCheckout(link)}: builds use this checkout` : "none: builds use the pinned commit"}`);
	if (fs.existsSync(SIBLING)) {
		const head = git(SIBLING, "rev-parse", "HEAD");
		console.log(`checkout ${describeCheckout(SIBLING)}${head === pinned ? " (the pinned commit)" : ""}`);
	}
}

function link(dir) {
	const target = path.resolve(dir || SIBLING);
	const manifest = fs.readFileSync(MANIFEST, "utf8");
	const engine = dependency(manifest, ENGINE)?.package ?? ENGINE;
	const name = fs.existsSync(path.join(target, "Cargo.toml")) ? /^\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m.exec(fs.readFileSync(path.join(target, "Cargo.toml"), "utf8"))?.[1] : null;
	if (name !== engine) {
		throw new Error(`${target} is not a checkout of the engine native/Cargo.toml depends on (package ${engine}${name ? `; that checkout's is ${name}` : ""})`);
	}
	fs.mkdirSync(path.dirname(LINK_FILE), { recursive: true });
	// (the profile viewer, a crate of the same repository, from the same checkout when it has one; cargo patches a
	// dependency by its package name)
	const viewer = path.join(target, "profile-view");
	const viewerPackage = dependency(manifest, VIEWER)?.package ?? VIEWER;
	const withViewer = fs.existsSync(path.join(viewer, "Cargo.toml"));
	fs.writeFileSync(LINK_FILE, [
		"# Written by `node tools/emulator.mjs link`: r-interface builds against this r-engine checkout",
		"# instead of the commit native/Cargo.toml pins (`node tools/emulator.mjs unlink` to go back)",
		`[patch."${emulatorUrl()}"]`,
		`${engine} = { path = "${target.replaceAll("\\", "/")}" }`,
		...(withViewer ? [`${viewerPackage} = { path = "${viewer.replaceAll("\\", "/")}" }`] : []),
		"",
	].join("\n"));
	// (cargo keeps a locked version that the checkout's does not match, a version bump say, and builds the pinned
	// commit with only a "patch was not used" warning: the lock is re-resolved onto the checkout)
	cargo("update", "-p", engine, ...(withViewer ? ["-p", viewerPackage] : []));
	console.log(`linked ${describeCheckout(target)}; ${settleLock()}`);
}

function unlink() {
	if (fs.existsSync(LINK_FILE)) fs.rmSync(LINK_FILE);
	if (fs.existsSync(path.dirname(LINK_FILE)) && !fs.readdirSync(path.dirname(LINK_FILE)).length) fs.rmdirSync(path.dirname(LINK_FILE));
	console.log(`unlinked: builds use ${pinnedCommit().slice(0, 12)}; ${settleLock()}`);
}

function pin(commit, url) {
	let rev = commit;
	const checkout = emulatorLink() || SIBLING;
	if (!rev) {
		rev = git(checkout, "rev-parse", "HEAD");
		if (!rev) throw new Error(`no commit given and no checkout at ${checkout}`);
		git(checkout, "fetch", "-q", "origin");
		if (!(git(checkout, "branch", "-r", "--contains", rev) || "").trim()) throw new Error(`${rev.slice(0, 12)} is not on ${url || emulatorUrl()} yet: push it first`);
	} else if (!/^[0-9a-f]{40}$/.test(rev)) {
		const full = git(fs.existsSync(SIBLING) ? SIBLING : ROOT, "rev-parse", rev);
		if (!full) throw new Error(`pin takes a full commit hash (or one the checkout beside this one knows): ${rev}`);
		rev = full;
	}
	if (commit && !engineHasCommit(rev, url ? { url } : undefined)) throw new Error(`${rev} is no commit on a branch of ${url || emulatorUrl()}: check the hash (a pin takes a pushed commit)`);
	const before = pinnedCommit();
	const saved = { manifest: fs.readFileSync(MANIFEST, "utf8"), lock: fs.readFileSync(LOCK, "utf8") };
	try {
		let text = saved.manifest.replaceAll(`rev = "${before}"`, `rev = "${rev}"`);
		if (url) {
			// (the packages as the new commit names them, read from a checkout of the new repository)
			const engine = packageAt(checkout, rev, "Cargo.toml");
			if (!engine) throw new Error(`--url needs a checkout of ${url} at ${checkout} (or linked) that has ${rev.slice(0, 12)}`);
			text = movedRepository(text, emulatorUrl(), url, { [ENGINE]: engine, [VIEWER]: packageAt(checkout, rev, "profile-view/Cargo.toml") });
		}
		fs.writeFileSync(MANIFEST, text);
		let settled = settleLock();
		const reader = archiveReaderWithEngine(fs.readFileSync(MANIFEST, "utf8"), fs.readFileSync(LOCK, "utf8"));
		if (reader) {
			fs.writeFileSync(MANIFEST, reader.manifest);
			settled = `${settleLock()}; r-object-archive ${reader.to.slice(0, 12)}, the engine's (was ${reader.from.slice(0, 12)})`;
		}
		console.log(`pinned ${rev.slice(0, 12)} (was ${before.slice(0, 12)})${url ? ` from ${url}` : ""}; ${settled}`);
	} catch (error) {
		// (a pin that cannot settle leaves the manifest and the lock as they were)
		fs.writeFileSync(MANIFEST, saved.manifest);
		fs.writeFileSync(LOCK, saved.lock);
		throw error;
	}
}

if (isMain(import.meta.url)) {
	const argv = process.argv.slice(2);
	const urlAt = argv.indexOf("--url");
	const url = urlAt >= 0 ? argv.splice(urlAt, 2)[1] : undefined;
	const [command, argument] = argv;
	try {
		if (urlAt >= 0 && (command !== "pin" || !url)) throw new Error("--url <git url> goes with pin");
		if (!command || command === "status") status();
		else if (command === "link") link(argument);
		else if (command === "unlink") unlink();
		else if (command === "pin") pin(argument, url);
		else throw new Error("usage: node tools/emulator.mjs status | link [<dir>] | unlink | pin [<commit>] [--url <git url>]");
	} catch (error) {
		console.error(`emulator: ${error.message}`);
		process.exit(1);
	}
}
