// Rojo project files (*.project.json) as engine mounts (`r-interface engine --mount / --instance`,
// the emulator's src/project.rs mount_at).
//
// - A DataModel tree (`"$className": "DataModel"`): each node with a `$path` mounts that directory
//   or file at its instance path (ReplicatedStorage/Shared, StarterPlayer/StarterPlayerScripts/...);
//   `$className` nodes without a `$path` below a service become instances of that class.
// - Any other tree (a plugin or model project: the root is `src` as a bare Folder under no service)
//   is mounted at `ReplicatedStorage/<project name>`, or where `--rojo-at Service/Name` says.
// - A node whose `$path` names another *.project.json is that project's tree, as Rojo builds it: the
//   tree's class, `$path` and children (paths relative to that file), then the node's own children;
//   the node's `$className` wins only over a Folder, and any other pair is refused. The tree's root
//   too, so a root that is a `$path` to a DataModel project, with more services beside it, is a
//   DataModel tree. Chains are followed; project files whose `$path`s form a cycle are refused.
// - `{ "optional": path }` that is missing leaves a node with a `$className` (or a service, or a place's own instance:
//   StarterPlayerScripts, StarterCharacterScripts, Terrain) as an instance of its class, with its children, and leaves out a
//   node with neither and its children, as rojo build 7.6.1 builds it; `$ignoreUnknownInstances` is ignored.
// - A node's `$properties` and `$attributes` change no mount: the engine gives them to the node's instance when it reads the
//   project itself (the emulator's project::apply_node_values: `r-engine run --rojo`, and r-interface's --rojo once it reads through
//   rojo::Tree::read_with), as `rojo build` 7.6.1 writes them; the mounts given here carry none, as they carry no globs. A
//   project they make Rojo refuse to parse is refused (valuesProblem), as the engine refuses it.
// - `globIgnorePaths` leaves out what `rojo build` 7.6.1 leaves out (the emulator's src/project/ignore_paths.rs):
//   each glob (globset 0.4.14's syntax: `*` and `?` cross `/`, `**/` any folders, `/**` what is below) is matched
//   with the path of each file or folder a mounted folder lists, from the project file's folder on and spelled as the
//   `$path`s spell it (`../shared/a.luau` below `"$path": "../shared"`); what matches makes nothing, nor does anything
//   below it. A `$path`'s own target and the files Rojo opens by path (a folder's init script and default.project.json)
//   are kept. A project inside the project adds its own globs, from its own folder, for its part of the tree; a glob
//   globset refuses refuses the project.
// - `emitLegacyScripts` (each project file's own, true when absent or null) changes no instance's name, only the class of
//   a `.server` / `.client` file and its init files (a Script of RunContext Server / Client when it is false, else a Script and
//   a LocalScript), which the engine gives (the emulator's src/project.rs ScriptKind::class); one that is no boolean refuses
//   the project, as `rojo build` 7.6.1 and the engine refuse it.
//
// `--mount Service/Name=<dir|file>` (repeatable, `;`-separated too) adds explicit mounts. instancePathOf names the
// instance a run mounts a story file at, for `r-interface compare` to ask Studio for.
// native/src/rojo.rs is the same in Rust (`r-interface render --rojo`, and `r-interface rojo-mounts <file>`, which
// tools/tests/cli.mjs compares with rojoMounts); its reader is the engine's (r_engine::rojo, which
// `r-engine run --rojo` uses too), so a rule changes here and in the engine together.

import fs from "node:fs";
import path from "node:path";

// Services a DataModel tree names at its top level (the engine checks the rest)
const isService = name => /^[A-Z]/.test(name);
// Instance path `segments` names a service, or a place's own instance Rojo names by its parent's class (the engine's
// rojo.rs is_place_instance, project.rs place_class): a node there needs no `$className` to be built
const PLACE_INSTANCES = new Set(["StarterPlayer/StarterPlayerScripts", "StarterPlayer/StarterCharacterScripts", "Workspace/Terrain"]);
const isPlaceInstance = segments => (segments.length === 1 && isService(segments[0])) || (segments.length === 2 && PLACE_INSTANCES.has(segments.join("/")));

// The folders Wally installs packages into
const WALLY_FOLDERS = ["Packages", "ServerPackages", "DevPackages"];

// What to say about a $path that does not exist (native/src/rojo.rs missing_path)
function missingPath(file, at, source) {
	const dir = path.dirname(file);
	const relative = path.relative(dir, source);
	const shown = relative && !relative.startsWith("..") && !path.isAbsolute(relative) ? relative : source;
	const wally = WALLY_FOLDERS.includes(path.basename(source)) && fs.existsSync(path.join(dir, "wally.toml")) ? `: run \`wally install\` in ${dir}` : "";
	return `${path.basename(file)} maps ${at.replaceAll("/", ".")} to ${shown}, which doesn't exist${wally}`;
}

// The *.project.json files in a folder, by name
function projectFilesIn(dir) {
	let names = [];
	try {
		names = fs.readdirSync(dir);
	} catch {
		return [];
	}
	return names.filter(name => isRojoProject(name)).map(name => path.join(dir, name)).filter(file => fs.statSync(file, { throwIfNoEntry: false })?.isFile()).sort();
}

// The project a folder names by itself (native/src/rojo.rs project_file_in): { file } for its default.project.json,
// else its only *.project.json; { several } when it has more and none is default.project.json; {} for none
export function projectFileIn(dir) {
	const fallback = path.join(dir, "default.project.json");
	if (fs.statSync(fallback, { throwIfNoEntry: false })?.isFile()) return { file: fallback };
	const files = projectFilesIn(dir);
	return files.length === 1 ? { file: files[0] } : files.length > 1 ? { several: files } : {};
}

export function isRojoProject(file) {
	return typeof file === "string" && /\.project\.json$/i.test(file);
}

// How many project files deep a `$path` chain can go (the engine's MAX_PROJECT_NESTING)
const MAX_PROJECT_NESTING = 32;

// A JSON object: not an array or null
const isObject = value => Boolean(value) && typeof value === "object" && !Array.isArray(value);

// Rojo's order of a project node's children (its ProjectNode keeps them in a BTreeMap; the engine's rojo.rs Node::children):
// by name, byte by byte in UTF-8, which is code point order: `10` before `9`, capitals before `_` before lower case, U+FF61
// before U+1F600. (JavaScript's own string order compares UTF-16 units, which puts U+1F600 first, and an object lists
// integer-like keys first.)
const byName = ([a], [b]) => Buffer.compare(Buffer.from(a, "utf8"), Buffer.from(b, "utf8"));

// `file` relative to `dir` when it is inside it (the engine's rojo.rs shown)
function shown(file, dir) {
	const relative = path.relative(dir, file);
	return relative && !relative.startsWith("..") && !path.isAbsolute(relative) ? relative : file;
}

// `file` as the cycle check compares it: its real path, when it has one
function identity(file) {
	try {
		return fs.realpathSync.native(file);
	} catch {
		return file;
	}
}

function readProject(file) {
	const text = fs.readFileSync(file, "utf8");
	try {
		return JSON.parse(text);
	} catch (error) {
		throw new Error(`${file}: ${error.message}`);
	}
}

// Why Rojo can't parse node `name`'s `$properties` or `$attributes` ("Failed to deserialize JSON"; the emulator's
// json_model NodeValues::new, whose words these are), as far as it shows without rbx-dom's value forms: either is no object,
// or a value is null or an array that is neither strings nor 2, 3, 4 or 12 numbers. (An object value, explicit or Attributes or
// a Font, is the engine's to read.) Undefined when nothing shows.
function valuesProblem(node, name) {
	const unreadable = value => value === null || (Array.isArray(value) && !value.every(item => typeof item === "string") && !(value.every(item => typeof item === "number") && [2, 3, 4, 12].includes(value.length)));
	for (const field of ["$properties", "$attributes"]) {
		if (!(field in node)) continue;
		const values = node[field];
		if (!isObject(values)) return `Failed to deserialize JSON: ${name}'s ${field} is not an object`;
		// (in name order, byte by byte, as the engine reads them)
		const bad = Object.entries(values).sort(byName).find(([, value]) => unreadable(value));
		if (bad) return `Failed to deserialize JSON: ${name}'s ${field}: ${bad[0]}: data did not match any variant of untagged enum UnresolvedValue`;
	}
	return undefined;
}

// Whether `c` separates a path's names, as globset and Rust's Path take it (`\` too on Windows)
const isSeparator = c => c === "/" || (path.sep === "\\" && c === "\\");

// A glob of `globIgnorePaths` as `rojo build` 7.6.1 reads one (globset 0.4.14's Glob::new, the emulator's
// src/project/ignore_paths.rs): a function telling whether it matches a whole `/`-separated path, byte by byte (`?` one
// byte, `*` any bytes, `/` too, `**` between separators any folders, `/**` at the end what is below, `[a-c]` / `[!a-c]` one
// byte, `{a,b}` either; `\` a separator on Windows, else an escape). Throws globset's words for a glob it refuses.
export function globMatcher(pattern) {
	const open = [[]];
	const chars = [...pattern];
	let index = 0;
	let last, before;
	const next = () => {
		before = last;
		last = chars[index++];
		return last;
	};
	const push = part => open[open.length - 1].push(part);
	const stars = () => {
		const prior = before;
		if (chars[index] !== "*") return push({ kind: "star" });
		next();
		const following = chars[index];
		const parts = open[open.length - 1];
		const first = parts.length === 0;
		if (first && (following === undefined || isSeparator(following))) {
			push({ kind: "folders" });
			next();
			return;
		}
		const inGroup = open.length > 1;
		// (`**` not between separators is two `*`)
		if (!first && ((prior !== undefined && isSeparator(prior)) || (inGroup && (prior === "," || prior === "{")))) {
			const end = following === undefined || (inGroup && (following === "," || following === "}"));
			if (end || isSeparator(following)) {
				// (what is before it is the separator, or a `**/` before that one, which this one adds nothing to)
				const popped = parts.pop();
				parts.push(popped && (popped.kind === "folders" || popped.kind === "below") ? popped : { kind: end ? "below" : "between" });
				if (!inGroup || !end) next();
				return;
			}
		}
		push({ kind: "star" });
		push({ kind: "star" });
	};
	const characterClass = () => {
		const negated = chars[index] === "!" || chars[index] === "^";
		if (negated) next();
		const ranges = [];
		let first = true, inRange = false;
		for (;;) {
			const c = next();
			if (c === undefined) throw new Error("unclosed character class; missing ']'");
			if (c === "]" && !first) break;
			if (c === "-" && !first && !inRange) inRange = true;
			else if (inRange) {
				inRange = false;
				const range = ranges[ranges.length - 1];
				if (range) {
					range[1] = c;
					if (range[1].codePointAt(0) < range[0].codePointAt(0)) throw new Error(`invalid range; '${range[0]}' > '${range[1]}'`);
				}
			} else ranges.push([c, c]);
			first = false;
		}
		if (inRange) ranges.push(["-", "-"]);
		push({ kind: "class", negated, ranges });
	};
	for (let c; (c = next()) !== undefined;) {
		if (c === "?") push({ kind: "any" });
		else if (c === "*") stars();
		else if (c === "[") characterClass();
		else if (c === "{" && open.length > 1) throw new Error("nested alternate groups are not allowed");
		else if (c === "{") open.push([]);
		// (a `}` without a `{` is nothing)
		else if (c === "}") push({ kind: "either", groups: open.splice(1) });
		else if (c === "," && open.length > 1) open.push([]);
		else if (c === "\\" && path.sep === "\\") push({ kind: "literal", c: "/" });
		else if (c === "\\") {
			const escaped = next();
			if (escaped === undefined) throw new Error("dangling '\\'");
			push({ kind: "literal", c: escaped });
		} else push({ kind: "literal", c });
	}
	if (open.length !== 1) throw new Error("unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)");
	// As a regular expression over the path's UTF-8 bytes, each a latin1 character
	const byte = value => `\\x${value.toString(16).padStart(2, "0")}`;
	const bytes = text => [...Buffer.from(text, "utf8")];
	const emit = parts => parts.map(part => {
		switch (part.kind) {
			case "literal": return bytes(part.c).map(byte).join("");
			case "any": return "[\\s\\S]";
			case "star": return "[\\s\\S]*";
			case "folders": return "(?:|[\\s\\S]*/)";
			case "below": return "/[\\s\\S]*";
			case "between": return "/(?:|[\\s\\S]*/)";
			case "class": {
				// (globset writes a class's characters out as their bytes: `[é]` is either byte of é, and a range runs
				// from its first character's last byte to its last character's first)
				const set = new Array(256).fill(part.negated);
				for (const [first, lastChar] of part.ranges) {
					const low = bytes(first), high = bytes(lastChar);
					if (first === lastChar) {
						for (const value of low) set[value] = !part.negated;
						continue;
					}
					for (const value of [...low.slice(0, -1), ...high.slice(1)]) set[value] = !part.negated;
					for (let value = low[low.length - 1]; value <= high[0]; value++) set[value] = !part.negated;
				}
				const members = set.flatMap((on, value) => (on ? [byte(value)] : []));
				return members.length ? `[${members.join("")}]` : "(?!)";
			}
			// (an empty alternative is none: `{,a}` is `a`)
			case "either": return `(?:${part.groups.filter(group => group.length).map(emit).join("|")})`;
		}
		return "";
	}).join("");
	const parts = open[0];
	const regex = new RegExp(`^(?:${parts.length === 1 && parts[0].kind === "folders" ? "[\\s\\S]*" : emit(parts)})$`);
	return text => regex.test(Buffer.from(text, "utf8").toString("latin1"));
}

// The globs of a project file's `globIgnorePaths` (none when it names none), or the project refused as the engine
// refuses it: for those, and for an `emitLegacyScripts` that is no boolean (the emulator's emits_legacy_scripts)
function projectGlobs(project, file) {
	const emit = project.emitLegacyScripts;
	if (emit !== undefined && emit !== null && typeof emit !== "boolean") throw new Error(`${file}: not a valid Rojo project (emitLegacyScripts is not a boolean)`);
	if (project.globIgnorePaths === undefined) return [];
	const list = project.globIgnorePaths;
	if (!Array.isArray(list) || list.some(item => typeof item !== "string")) throw new Error(`${file}: not a valid Rojo project (globIgnorePaths: not a list of strings)`);
	return list.map(pattern => {
		try {
			return { pattern, matches: globMatcher(pattern) };
		} catch (error) {
			throw new Error(`${file}: not a valid Rojo project (globIgnorePaths: error parsing glob '${pattern}': ${error.message})`);
		}
	});
}

// Paths spelled as Rust's Path spells them, where the engine matches globs with them: joined without normalizing
// (`a/./b` stays), names compared one by one (`.` names and repeated separators skipped)
const spelling = {
	// Each name of `text` with where it ends: `.` names after the first are skipped, as Path::components does
	names(text) {
		const names = [];
		let start = 0;
		for (let at = 0; at <= text.length; at++) {
			if (at < text.length && !isSeparator(text[at])) continue;
			const name = text.slice(start, at);
			if (name && !(name === "." && names.length)) names.push({ name, start, end: at });
			start = at + 1;
		}
		return names;
	},
	join: (base, relative) => (path.isAbsolute(relative) ? relative : !base ? relative : isSeparator(base[base.length - 1]) ? base + relative : base + path.sep + relative),
	parent(text) {
		const names = spelling.names(text);
		return names.length > 1 ? text.slice(0, names[names.length - 2].end) : "";
	},
	// `text` past `base`'s names, from its next name on; null when it doesn't start with them (a drive letter's case aside)
	strip(text, base) {
		const names = spelling.names(text), prefix = spelling.names(base);
		const same = (a, b, at) => a === b || (at === 0 && /^[A-Za-z]:$/.test(a) && a.toLowerCase() === b.toLowerCase());
		if (prefix.length > names.length || prefix.some((part, at) => !same(part.name, names[at].name, at))) return null;
		return names.length === prefix.length ? "" : text.slice(names[prefix.length].start);
	},
	// The prefix a glob's paths start with below `folder`: its path from `base` on, up to the separator before a name
	prefix(base, folder) {
		const entry = spelling.strip(spelling.join(folder, "x"), base);
		return entry === null ? null : entry.slice(0, -1).replaceAll("\\", "/");
	},
};

// [{ kind: "mount" | "instance", path: "Service/Name", value }] for a project file, in the order Rojo builds its tree
// (`onPath(source)` sees every $path before it is checked: --git-ref extracts it there; `quiet` leaves out the
// warnings for $paths that don't exist; `ignored`: each mount also lists what the project files' globIgnorePaths leave
// out of it, as `ignored: [{ pattern, matches, prefix }]`, each glob with the path its entries start with, which
// `r-interface rojo-mounts` has no place for)
//
// The tree is built first, then placed (the engine's rojo.rs walk): a node is { className, source, children },
// its source { kind: "found" | "missing" | "skipped", path, ignored } for a `$path` that isn't a project file, else null.
export function rojoMounts(projectFile, { at, onPath, quiet, ignored: listIgnored } = {}) {
	const file = path.resolve(projectFile);
	const project = readProject(file);
	if (!isObject(project) || !isObject(project.tree)) throw new Error(`${file}: not a Rojo project (no "tree")`);
	// The project files the node being built sits in, the outermost first
	const files = [{ file, real: identity(file) }];
	// Their globIgnorePaths, each with its project file's folder as the `$path`s to it spell it
	const globs = projectGlobs(project, file).map(glob => ({ ...glob, folder: path.dirname(file) }));
	// Node `name` (its `$path`s relative to `base`, which the project files' `$path`s spell `spelled`) as Rojo builds it
	// (snapshot_project_node in Rojo's src/snapshot_middleware/project.rs): a `$path` to another project file makes the
	// node that project's tree, and the node's own children follow its children, by name (byName)
	const build = (node, name, base, spelled) => {
		const built = { className: typeof node.$className === "string" ? node.$className : undefined, source: null, children: [] };
		const optional = isObject(node.$path);
		const pathValue = optional ? node.$path.optional : node.$path;
		if (typeof pathValue === "string") {
			const source = path.resolve(base, pathValue);
			if (onPath) onPath(source);
			if (!fs.existsSync(source)) {
				built.source = { kind: optional ? "skipped" : "missing", path: source };
			} else if (isRojoProject(source)) {
				const referenced = buildProject(source, spelling.join(spelled, pathValue));
				built.className = combinedClass(name, built.className, referenced.className, source);
				built.source = referenced.source;
				built.children = referenced.children;
			} else {
				const at = spelling.join(spelled, pathValue);
				const ignored = globs.flatMap(glob => {
					const prefix = spelling.prefix(glob.folder, at);
					return prefix === null ? [] : [{ pattern: glob.pattern, matches: glob.matches, prefix }];
				});
				built.source = { kind: "found", path: source, ignored, spelled: at };
			}
		}
		const problem = valuesProblem(node, name);
		if (problem) throw new Error(`${files[files.length - 1].file}: not a valid Rojo project (${problem})`);
		const own = Object.entries(node).filter(([childName, child]) => !childName.startsWith("$") && isObject(child));
		for (const [childName, child] of own.sort(byName)) built.children.push([childName, build(child, childName, base, spelled)]);
		return built;
	};
	// The tree of project file `source`, which a `$path` names (`spelled`: as the `$path`s to it spell it); nothing for a
	// file without a tree. A file already among `files` is refused: a project can't include itself.
	const buildProject = (source, spelled) => {
		const real = identity(source);
		const first = files.findIndex(seen => seen.real === real);
		if (first >= 0) {
			const cycle = [...files.slice(first).map(seen => seen.file), source].map(seen => shown(seen, path.dirname(file)));
			throw new Error(`${file}: the project files' $paths form a cycle (${cycle.join(" -> ")}): a project can't include itself`);
		}
		if (files.length > MAX_PROJECT_NESTING) throw new Error(`${file}: project nesting too deep`);
		const referenced = readProject(source);
		if (!isObject(referenced) || !isObject(referenced.tree)) return { className: undefined, source: null, children: [] };
		const folder = spelling.parent(spelled) || path.dirname(source);
		const outer = globs.length;
		globs.push(...projectGlobs(referenced, source).map(glob => ({ ...glob, folder })));
		files.push({ file: source, real });
		try {
			return build(referenced.tree, "tree", path.dirname(source), folder);
		} finally {
			files.pop();
			globs.length = outer;
		}
	};
	// Rojo's rule for a node whose `$path` names a project: the project root's class, or the node's own `$className`
	// when the root's is a Folder or names none; both with another root class is refused
	const combinedClass = (name, own, fromPath, source) => {
		if (own !== undefined && fromPath !== undefined && fromPath !== "Folder") {
			const inFile = files[files.length - 1].file;
			throw new Error(`${inFile}: ${name} has "$className": "${own}" and a $path to ${shown(source, path.dirname(inFile))}, whose tree is a ${fromPath}: Rojo takes both only when the $path is a Folder`);
		}
		return own ?? fromPath;
	};
	const mounts = [];
	const missing = [];
	// The mounts of built node `node` at instance path `segments`, then its children's below it
	const place = (node, segments) => {
		const at = segments.join("/");
		// (a node whose optional `$path` is missing is one with no `$path` when Rojo can give it a class; else it is left out with
		// its children: rojo build 7.6.1, the engine's rojo.rs from d58e8b93 on)
		const skipped = node.source?.kind === "skipped";
		if (skipped && node.className === undefined && !isPlaceInstance(segments)) return;
		if (node.source?.kind === "found") mounts.push({ kind: "mount", path: at, value: node.source.path, ...(listIgnored ? { ignored: node.source.ignored, spelled: node.source.spelled } : {}) });
		else if (node.source?.kind === "missing") missing.push([at, node.source.path]);
		else if ((!node.source || skipped) && node.className !== undefined && segments.length > 1) mounts.push({ kind: "instance", path: at, value: node.className });
		for (const [name, child] of node.children) place(child, [...segments, name]);
	};
	// (the root's class is the one its project files give: a tree that is a `$path` to a DataModel project is one)
	const tree = build(project.tree, "tree", path.dirname(file), path.dirname(file));
	if (tree.className === "DataModel") {
		for (const [name, child] of tree.children) {
			if (!isService(name)) throw new Error(`${file}: ${name} at the top of a DataModel tree is not a service`);
			place(child, [name]);
		}
	} else {
		const segments = at && at !== true ? String(at).split(/[/\\]/).filter(Boolean) : ["ReplicatedStorage", String(project.name || "Project")];
		if (segments.length < 2) throw new Error(`--rojo-at ${at}: needs Service/Name`);
		place(tree, segments);
	}
	if (!quiet) for (const [where, source] of missing) process.stderr.write(`r-interface: warning: ${missingPath(file, where, source)}\n`);
	return mounts;
}

// Whether a project's tree is a DataModel (native/src/rojo.rs is_data_model): its "$className", or with none a root
// `$path` to a project file whose tree is one
export function isDataModel(file) {
	for (let depth = 0; depth < MAX_PROJECT_NESTING; depth++) {
		let tree;
		try {
			tree = JSON.parse(fs.readFileSync(file, "utf8"))?.tree;
		} catch {
			return false;
		}
		if (!isObject(tree)) return false;
		if (typeof tree.$className === "string") return tree.$className === "DataModel";
		if (typeof tree.$path !== "string" || !isRojoProject(tree.$path)) return false;
		file = path.resolve(path.dirname(file), tree.$path);
	}
	return false;
}

// The DataModel projects beside `pkg`, a project whose tree is not a DataModel, that mount file `source`
// (native/src/rojo.rs data_models_beside): a Wally package's own tree runs its stories only in the dev project that has
// its dependencies as siblings
function dataModelsBeside(pkg, source) {
	if (isDataModel(pkg)) return [];
	const real = file => {
		try {
			return fs.realpathSync.native(file);
		} catch {
			return path.resolve(file);
		}
	};
	const inside = (child, parent) => {
		const relative = path.relative(parent, child);
		return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
	};
	const mounts = file => {
		try {
			return rojoMounts(file, { quiet: true }).filter(mount => mount.kind === "mount").map(mount => real(mount.value));
		} catch {
			return [];
		}
	};
	const target = real(source);
	return projectFilesIn(path.dirname(pkg)).filter(file => path.basename(file) !== path.basename(pkg) && isDataModel(file) && mounts(file).some(mounted => inside(target, mounted)));
}

// The run's Rojo project file: --rojo <file>, or --project <file.project.json>
export function rojoFileOf(args) {
	return args.rojo && args.rojo !== true ? String(args.rojo) : isRojoProject(args.project) ? String(args.project) : null;
}

// Every mount of a run: --rojo <file> (or --project <file.project.json>) and --mount entries (`quiet`: rojoMounts'); a
// Rojo project's mounts list what its globIgnorePaths leave out (rojoMounts' `ignored`)
export function runMounts(args, { onPath, quiet } = {}) {
	const mounts = [];
	const rojo = rojoFileOf(args);
	if (rojo) mounts.push(...rojoMounts(rojo, { at: args["rojo-at"], onPath, quiet, ignored: true }));
	return [...mounts, ...explicitMounts(args)];
}

// A run's --mount entries
function explicitMounts(args) {
	const mounts = [];
	const explicit = args.mount === undefined || args.mount === true ? [] : (Array.isArray(args.mount) ? args.mount : [args.mount]);
	for (const item of explicit.flatMap(value => String(value).split(";")).filter(Boolean)) {
		const index = item.indexOf("=");
		if (index <= 0) throw new Error(`--mount ${item}: expected Service/Name=<dir|file>`);
		mounts.push({ kind: "mount", path: item.slice(0, index), value: path.resolve(item.slice(index + 1)) });
	}
	return mounts;
}

// The options that choose a run's project: with any of them no project is detected
const PROJECT_OPTIONS = ["rojo", "project", "roots", "mount", "place", "rojo-at", "git-ref"];

// The project file a run with no project options mounts (native/src/rojo.rs detect): with no --rojo,
// --project, --roots, --mount, --place and no R_INTERFACE_PROJECT, a --story or --module outside the default project
// mounts the project file nearest it (its folder or a parent: projectFileIn), else the current directory's; a project
// whose tree is not a DataModel gives way to the one DataModel project beside it that mounts the story
// (native/src/rojo.rs project_for_source). Sets args.rojo and returns the line saying so; a nearest folder with several
// project files is named instead; else null.
export function detectRojoProject(args, defaultProject) {
	if (PROJECT_OPTIONS.some(key => args[key] !== undefined && args[key] !== false)) return null;
	if (process.env.R_INTERFACE_PROJECT) return null;
	const source = ["story", "module"].map(key => args[key]).find(value => value && value !== true);
	if (!source) return null;
	let file = path.resolve(String(source));
	try {
		file = fs.realpathSync.native(file);
	} catch {
		// a missing source is reported by the run
	}
	const real = dir => {
		try {
			return fs.realpathSync.native(dir);
		} catch {
			return path.resolve(dir);
		}
	};
	const project = real(defaultProject);
	const inside = (child, parent) => {
		const relative = path.relative(parent, child);
		return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
	};
	if (inside(file, project)) return null;
	const dirs = [];
	for (let dir = path.dirname(file); ; dir = path.dirname(dir)) {
		dirs.push(dir);
		if (path.dirname(dir) === dir) break;
	}
	dirs.push(process.cwd());
	for (const dir of dirs) {
		const { file: found, several } = projectFileIn(dir);
		if (several) return `r-interface: warning: ${dir} has several Rojo projects (${several.map(file => path.basename(file)).join(", ")}), so none was mounted: pass --rojo <file> to mount one`;
		if (!found) continue;
		const beside = dataModelsBeside(found, file);
		const what = path.basename(file);
		const why = beside.length === 1
			? `${path.basename(found)} beside it is the package's own tree, not a DataModel, and this is the one DataModel project there that mounts ${what}; `
			: beside.length > 1 ? `this is the package's own tree, not a DataModel, and several DataModel projects beside it mount ${what} (${beside.map(other => path.basename(other)).join(", ")}); ` : "";
		args.rojo = beside.length === 1 ? beside[0] : found;
		const mounted = rojoMounts(args.rojo).filter(mount => mount.kind === "mount").map(mount => mount.path.replaceAll("/", "."));
		return `r-interface: Rojo project ${args.rojo} (found beside the story; ${why}--rojo picks another): mounted ${mounted.length ? mounted.join(", ") : "nothing"}`;
	}
	return null;
}

// The suffixes of the files the engine mounts as scripts, the first that matches naming one, each in lower case alone as
// in Rojo's rules (the emulator's src/project.rs SCRIPT_SUFFIXES: `A.LUAU` makes nothing, `E.Server.luau` is a
// ModuleScript "E.Server", `.plugin.luau` a Script that runs in a plugin)
const SCRIPT_SUFFIXES = [".server.luau", ".server.lua", ".client.luau", ".client.lua", ".plugin.luau", ".plugin.lua", ".luau", ".lua"];

// The files that make a folder a script, in the order the engine looks for them as Rojo does: a module before a server
// script before a client one (the emulator's src/project.rs INIT_SCRIPTS)
const INIT_SCRIPTS = ["init.luau", "init.lua", "init.server.luau", "init.server.lua", "init.client.luau", "init.client.lua"];

// Whether the engine finds a folder's init files by path in any case: it looks them up by path as Rojo does, so the
// file system's case rule decides, and NTFS and APFS ignore case
const CASELESS_INIT = process.platform === "win32" || process.platform === "darwin";

// The instance name of script file `name` (its name less the suffix: Foo.story.luau is Foo.story), or null for a file
// the engine doesn't mount as a script. As Rojo names them (the emulator's src/project.rs script_info): a file named
// only by a suffix loses a .server, .client or .plugin one whole (.server.luau is a Script named "") and keeps a
// module's (.luau is a ModuleScript named .luau)
function scriptName(name) {
	const suffix = SCRIPT_SUFFIXES.find(suffix => name.endsWith(suffix));
	if (suffix === undefined) return null;
	const stem = name.slice(0, name.length - suffix.length);
	return stem === "" && !/^\.(server|client|plugin)\./.test(suffix) ? name : stem;
}

// The parts of `file`'s path below `dir` ([] for `dir` itself), or null when it isn't inside
function partsBelow(dir, file) {
	const relative = path.relative(dir, file);
	if (relative === "") return [];
	return relative.startsWith("..") || path.isAbsolute(relative) ? null : relative.split(/[/\\]/);
}

// The names in folder `dir` as the engine's init lookup compares them, lowercased where it ignores case ([] for one that
// can't be read)
function initNames(dir) {
	try {
		return fs.readdirSync(dir).map(name => (CASELESS_INIT ? name.toLowerCase() : name));
	} catch {
		return [];
	}
}

// The path a glob rule's entries start with in folder `dir` (the emulator's IgnoreRule::prefix_of): its prefix, then the
// folder's path below the rule's `root`; null for a folder outside it
function prefixOf(rule, dir) {
	const relative = path.relative(rule.root, dir);
	if (relative === "") return rule.prefix;
	return relative.startsWith("..") || path.isAbsolute(relative) ? null : `${rule.prefix}${relative.split(path.sep).join("/")}/`;
}

// Whether globIgnorePaths `rules` leave entry `name` of folder `dir` out (the emulator's LeftOut)
const leftOut = (rules, dir, name) => rules.some(rule => {
	const prefix = prefixOf(rule, dir);
	return prefix !== null && rule.matches(prefix + name);
});

// Where `target` is when folder `dir`, which holds a default.project.json, mounts as that project (Rojo mounts such a
// folder as its project "instead of anything else in it"; the engine's nested_project): below its mounts (rojoMounts),
// placed at `parent` and then the project's `name`, else `name` (`named`: the name the folder mounts under, kept).
// undefined when the engine mounts the folder as it is (no project there, an unreadable one, a DataModel tree, nested
// too deep); null when the project doesn't mount `target`. `rules`, the globIgnorePaths around the folder, go on
// below the project's `$path`s, beside the project's own.
function nestedPath(target, dir, parent, name, depth, named, rules = []) {
	let file;
	try {
		file = fs.readdirSync(dir).find(entry => entry.toLowerCase() === "default.project.json");
	} catch {
		// not a folder that can be read
	}
	if (!file) return undefined;
	file = path.join(dir, file);
	if (depth >= MAX_PROJECT_NESTING || isDataModel(file)) return undefined;
	let mounts;
	try {
		const project = readProject(file);
		if (!isObject(project) || !isObject(project.tree)) return undefined;
		const at = [...parent, named || typeof project.name !== "string" ? name : project.name];
		mounts = rojoMounts(file, { at: at.join("/"), quiet: true, ignored: true });
	} catch {
		return undefined;
	}
	for (const mount of mounts) {
		if (mount.kind !== "mount") continue;
		const root = path.resolve(mount.value);
		// (the rules around the folder, their paths going on along the `$path`, then the project's own)
		const along = spelling.prefix(dir, mount.spelled);
		const carried = along === null ? [] : rules.flatMap(rule => {
			const before = prefixOf(rule, dir);
			return before === null ? [] : [{ ...rule, root, prefix: before + along }];
		});
		const own = mount.ignored.map(rule => ({ ...rule, root }));
		// (a `$path` of "." is the folder itself, mounted as it is)
		const found = mountedPath(target, mount.path.split("/"), root, depth + 1, root === path.resolve(dir), [...carried, ...own]);
		if (found) return found;
	}
	return null;
}

// The instance path of `target` when the engine mounts `value` (a file or folder) at instance path `at` (the emulator's
// src/project.rs mount_at: a folder at a service gives the service its contents, else it becomes the instance named
// last), or null when it doesn't mount it there. `plain`: the folder's own default.project.json is not read. `rules`:
// the globIgnorePaths that reach the folder ({ matches, prefix, root }), which leave out the entries they match and
// what is below them, but not a file Rojo opens by path (the folder's init script).
function mountedPath(target, at, value, depth = 0, plain = false, rules = []) {
	const parts = partsBelow(value, target);
	if (!parts) return null;
	// A file mounts under its mount's name (never as a service)
	if (!parts.length) return at.length > 1 ? at : null;
	// (names starting with a dot mount as any other, but nothing in a .git below the mount: it mounts as an empty Folder)
	if (parts.slice(0, -1).includes(".git")) return null;
	if (at.length > 1 && !plain) {
		const nested = nestedPath(target, value, at.slice(0, -1), at[at.length - 1], depth, true, rules);
		if (nested !== undefined) return nested;
	}
	const segments = [...at];
	let dir = value;
	for (const [index, part] of parts.entries()) {
		if (index === parts.length - 1) {
			// An init script is its folder when it is the first of init.luau, ..., init.client.lua there and the folder is
			// no service's top (a folder at a service gives the service its contents)
			const key = CASELESS_INIT ? part.toLowerCase() : part;
			if (INIT_SCRIPTS.includes(key) && segments.length > 1) {
				const names = initNames(dir);
				if (INIT_SCRIPTS.find(init => names.includes(init)) === key) return segments;
			}
			if (leftOut(rules, dir, part)) return null;
			// Any other script is a child by its own rule (init.story.luau a ModuleScript "init.story"), but an init file
			// spelled exactly makes no child of its own (an Init.luau its folder found is also a child "Init")
			const name = scriptName(part);
			return name === null || INIT_SCRIPTS.includes(part) ? null : [...segments, name];
		}
		if (leftOut(rules, dir, part)) return null;
		dir = path.join(dir, part);
		const nested = nestedPath(target, dir, segments, part, depth, false, rules);
		if (nested !== undefined) return nested;
		segments.push(part);
	}
	return null;
}

// The instance path ([names]) the engine mounts script file `file` at in a run with layout roots `roots`
// (<root>/<Service>/...: --roots, a project's places) and `mounts` (runMounts: a Rojo project, --mount), as the emulator's
// src/project.rs names what it mounts: a script by its file name less its suffix, an init script as its folder, a folder
// with a default.project.json as that project, nothing in a .git below a mount. So `r-interface compare` asks Studio for
// the module the offline run requires. The first mount that holds the file wins, then the first root; null when none
// does (render then runs the file as a fixture of its own).
export function instancePathOf(file, { roots = [], mounts = [] } = {}) {
	const resolved = path.resolve(String(file));
	let real = resolved;
	try {
		real = fs.realpathSync.native(resolved);
	} catch {
		// a missing file is in no mount
	}
	for (const target of new Set([resolved, real])) {
		for (const mount of mounts) {
			if (mount.kind !== "mount") continue;
			const root = path.resolve(mount.value);
			const rules = (mount.ignored || []).map(rule => ({ ...rule, root }));
			const found = mountedPath(target, String(mount.path).split(/[/\\]/).filter(Boolean), root, 0, false, rules);
			if (found) return found;
		}
		for (const root of roots) {
			const parts = partsBelow(path.resolve(root), target);
			if (!parts || parts.length < 2 || !isService(parts[0])) continue;
			const found = mountedPath(target, [parts[0]], path.join(path.resolve(root), parts[0]));
			if (found) return found;
		}
	}
	return null;
}

// Engine arguments for the mounts
export function mountArgs(mounts) {
	return mounts.flatMap(mount => [mount.kind === "instance" ? "--instance" : "--mount", `${mount.path}=${mount.value}`]);
}

// Engine arguments for a run's mounts: its Rojo project as `--rojo <file>` [`--rojo-at Service/Name`], whose tree the
// engine reads with what its globIgnorePaths leave out (native/src/rojo.rs; a project it refuses is refused here first,
// runMounts), then the --mount entries
export function projectArgs(args) {
	const explicit = mountArgs(explicitMounts(args));
	const rojo = rojoFileOf(args);
	if (!rojo) return explicit;
	rojoMounts(rojo, { at: args["rojo-at"], quiet: true });
	const at = args["rojo-at"] && args["rojo-at"] !== true ? ["--rojo-at", String(args["rojo-at"])] : [];
	return ["--rojo", path.resolve(rojo), ...at, ...explicit];
}
