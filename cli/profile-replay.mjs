// Stage only the inputs a replay reads. Doing this before launching the binary also works with a saved --exe.
import fs from "node:fs";
import path from "node:path";

// The clock tape contains signed 64-bit integers. Replace only JSON string tokens so every clock bit survives.
export function relocate(text, cwd, root) {
	return text.replace(/"(?:[^"\\]|\\.)*"/g, token => {
		const value = JSON.parse(token);
		if (!path.isAbsolute(value)) return token;
		const relative = path.relative(cwd, value);
		if (relative === ".." || relative.startsWith(".." + path.sep) || path.isAbsolute(relative)) return token;
		return JSON.stringify(path.join(root, relative));
	});
}

export function profileArgsForReplay(argv) {
	const index = argv.indexOf("--app-root");
	if (argv[0] !== "replay" || index === -1 || process.env.R_INTERFACE_PROFILE_APP_ROOT === "0") return argv;
	const args = argv.slice();
	const [, copy] = args.splice(index, 2);
	const out = args.indexOf("--out");
	const destination = out >= 0 && args[out + 1];
	const source = args[1];
	if (!source || source.startsWith("--") || !copy || copy.startsWith("--") || !destination || destination.startsWith("--") || args.includes("--app-root")) {
		throw new Error("usage: profile replay <profile> --app-root <copy> --out <dir>");
	}
	const root = path.resolve(copy);
	if (!fs.statSync(root).isDirectory()) throw new Error("--app-root needs a directory");
	const read = name => fs.readFileSync(path.join(source, name), "utf8");
	const manifest = read("play-profile.json");
	const cwd = JSON.parse(manifest).cwd;
	if (!cwd || !path.isAbsolute(cwd)) throw new Error("missing recorded working directory");
	const output = path.resolve(destination);
	if (path.relative(source, output) === "") throw new Error("--out would overwrite the profile");
	fs.mkdirSync(output, { recursive: true });
	const staged = fs.mkdtempSync(path.join(output, "profile-"));
	fs.writeFileSync(path.join(staged, "play-profile.json"), relocate(manifest, cwd, root));
	fs.writeFileSync(path.join(staged, "segments.jsonl"), relocate(read("segments.jsonl"), cwd, root));
	for (const name of ["inputs.jsonl", "checkpoints.jsonl", "shots.jsonl"]) {
		fs.copyFileSync(path.join(source, name), path.join(staged, name));
	}
	const shots = path.join(source, "shots");
	if (fs.existsSync(shots)) fs.cpSync(shots, path.join(staged, "shots"), { recursive: true });
	args[1] = staged;
	return args;
}
