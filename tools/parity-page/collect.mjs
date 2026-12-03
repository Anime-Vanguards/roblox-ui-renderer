#!/usr/bin/env node
// rur's parity data for the parity page (README.md here), from the records CI's Rust tests wrote with
// RUR_PARITY_RECORDS set (native/src/parity_record.rs: one <id>.json per group, every case compared and the ones that
// differ from the client, known differences included).
//
//   node tools/parity-page/collect.mjs --records <dir> --out <parity.json> [--repo <owner/name>] [--commit <sha>]
//
// --repo and --commit default to CI's GITHUB_REPOSITORY and GITHUB_SHA. The tests whose cases need Studio's fonts
// (text measurement) skip on a CI runner and record nothing, so text is not a category here.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

// Each category's groups: [record id, name, the client capture it compares with]
export const CATEGORIES = [
	{
		id: 'layout',
		name: 'Layout',
		match: 'An object matches when its position and size equal the client\'s.',
		groups: [
			['layout-autosize-constraint', 'AutomaticSize with padding and size constraints', 'data/studio/whole/autosize-constraint.json'],
			['layout-autosize-measure', 'AutomaticSize measuring', 'data/studio/whole/autosize-measure.json'],
			['layout-autosize-aspect', 'AutomaticSize with aspect ratios', 'data/studio/whole/autosize-aspect.json'],
			['layout-float32', 'Lists, grids and canvases', 'data/studio/whole/layout-f32.json'],
			['layout-canvas-1x', 'Canvas children at device scale 1', 'data/studio/whole/layout-f32-1x.json'],
			['layout-canvas-2x', 'Canvas children at device scale 2', 'data/studio/whole/layout-f32-2x.json'],
		],
	},
	{
		id: 'navigation',
		name: 'Gamepad navigation',
		match: 'A press matches when it selects what the client selected.',
		groups: [
			['navigation-buttons', 'D-pad presses', 'data/studio/navigation-random-scenes.json'],
			['navigation-stick', 'Thumbstick pushes', 'data/studio/navigation-stick-scenes.json'],
		],
	},
];

export function collect(records, { repo, commit, measured = new Date().toISOString() }) {
	const version = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8')).version ?? null;
	const categories = CATEGORIES.map((cat) => {
		const clients = new Set();
		const groups = cat.groups.map(([id, name, capture]) => {
			const file = join(records, `${id}.json`);
			if (!existsSync(file)) throw new Error(`collect: no ${file}: run the Rust tests with RUR_PARITY_RECORDS set`);
			const record = JSON.parse(readFileSync(file, 'utf8'));
			const client = /Roblox (\d+\.\d+)\.\S+ client/.exec(JSON.parse(readFileSync(join(ROOT, capture), 'utf8')).studio ?? '')?.[1];
			if (!client) throw new Error(`collect: ${capture} does not name the Roblox client it was captured in`);
			clients.add(client);
			return { name, total: record.total, match: record.match, failing: record.failing };
		});
		return { id: cat.id, name: cat.name, match: cat.match, roblox: `Roblox ${[...clients].sort().join(' and ')} client`, groups };
	});
	return { schema: 1, engine: 'rur', repo, commit, version, measured, categories };
}

function main(argv) {
	const opts = { repo: process.env.GITHUB_REPOSITORY, commit: process.env.GITHUB_SHA };
	for (let i = 0; i < argv.length; i += 2) opts[argv[i].replace(/^--/, '')] = argv[i + 1];
	if (!opts.records || !opts.out || !opts.repo || !opts.commit) throw new Error('usage: collect.mjs --records <dir> --out <parity.json> [--repo <owner/name>] [--commit <sha>]');
	writeFileSync(opts.out, `${JSON.stringify(collect(opts.records, opts), null, '\t')}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exit(1); }
}
