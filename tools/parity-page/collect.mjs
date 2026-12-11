#!/usr/bin/env node
// r-interface's parity data for the parity page (README.md here), from the records CI's Rust tests wrote with
// R_INTERFACE_PARITY_RECORDS set (native/src/parity_record.rs: one <id>.json per group, every case compared and the ones that
// differ from the client, known differences included), and the Play scenarios' record tools/play/run.mjs wrote there as
// play.json (tools/play/README.md).
//
//   node tools/parity-page/collect.mjs --records <dir> --out <parity.json> [--results <results.json>]
//       [--siblings <folder or site>] [--repo <owner/name>] [--commit <sha>]
//
// --repo and --commit default to CI's GITHUB_REPOSITORY and GITHUB_SHA. The tests whose cases need Studio's fonts
// (text measurement) skip on a CI runner and record nothing, so text is not a category here.
//
// Play: a scenario is a case and its steps are its results, each compared with the client's capture
// (data/studio/play/). A step that differs links to the failing cases elsewhere that cause it (tools/play/causes.json),
// on this site or r-engine's or r-object's: --siblings is where their parity.json are (<it>/<repo>/parity.json, a folder or a site;
// by default this owner's GitHub Pages in CI), and a cause that names a case they don't have stops the collect.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { captureFile, id, loadCauses, loadScenarios, sameLine, SAME_FRAME, scenarioLine, stepLine } from '../play/scenarios.mjs';
import { ENGINES, slugs } from './render.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const CLIENT = /Roblox (\d+\.\d+)\.\S+ client/;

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

const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

function recordedCategories(records) {
	return CATEGORIES.map((cat) => {
		const clients = new Set();
		const groups = cat.groups.map(([recordId, name, capture]) => {
			const file = join(records, `${recordId}.json`);
			if (!existsSync(file)) throw new Error(`collect: no ${file}: run the Rust tests with R_INTERFACE_PARITY_RECORDS set`);
			const record = readJson(file);
			const client = CLIENT.exec(readJson(join(ROOT, capture)).studio ?? '')?.[1];
			if (!client) throw new Error(`collect: ${capture} does not name the Roblox client it was captured in`);
			clients.add(client);
			return { name, total: record.total, match: record.match, failing: record.failing };
		});
		return { id: cat.id, name: cat.name, match: cat.match, roblox: `Roblox ${[...clients].sort().join(' and ')} client`, groups };
	});
}

// The three sites' parity data a cause can point into: r-interface's own (being collected) and its siblings', from a folder or a
// site (<source>/<repo>/parity.json)
export async function siblingSites(source) {
	const sites = {};
	for (const engine of ENGINES.filter((e) => e.key !== 'r-interface')) {
		const where = `${String(source).replace(/\/+$/, '')}/${engine.repo}/parity.json`;
		if (!/^https?:\/\//.test(source)) { sites[engine.key] = readJson(where); continue; }
		let last;
		for (let attempt = 0; attempt < 3 && !sites[engine.key]; attempt++) {
			try {
				const response = await fetch(where);
				if (!response.ok) throw new Error(`HTTP ${response.status}`);
				sites[engine.key] = await response.json();
			} catch (error) { last = error; }
		}
		if (!sites[engine.key]) throw new Error(`collect: could not read ${where}: ${last?.message}`);
	}
	return sites;
}

// A cause ({ engine, category, group, case? }) as a link into its site: { site, href, label, failing }. A cause whose
// category, group or case the site doesn't have is a dead link and throws.
export function causeLink(cause, sites) {
	const dead = (what) => new Error(`collect: dead link in tools/play/causes.json: ${cause.engine} has no ${what} (${JSON.stringify(cause)})`);
	const data = sites[cause.engine];
	const cat = data?.categories?.find((c) => c.id === cause.category);
	if (!cat) throw dead(`category ${cause.category}`);
	const index = cat.groups.findIndex((g) => g.name === cause.group);
	if (index < 0) throw dead(`group ${cause.group} in ${cat.id}`);
	const group = cat.groups[index];
	const href = `${cat.id}/${slugs(cat.groups.map((g) => g.name))[index]}/`;
	const label = `${cause.engine} › ${cat.name} › ${group.name}`;
	if (cause.case === undefined) return { site: cause.engine, href, label, failing: group.match < group.total };
	const cases = [...group.failing, ...(group.passing ?? [])];
	const at = cases.findIndex((c) => c.name === cause.case);
	if (at < 0) throw dead(`case ${cause.case} in ${cat.id} / ${group.name}`);
	return { site: cause.engine, href: `${href}#${slugs(cases.map((c) => c.name))[at]}`, label: `${label} › ${cause.case}`, failing: at < group.failing.length };
}

// The Play category and its results: a group per scenario group, a case per scenario, a result per step
export function playCategory(records, sites, { scenarios = loadScenarios(), causes = loadCauses(scenarios), root = ROOT } = {}) {
	const file = join(records, 'play.json');
	if (!existsSync(file)) throw new Error(`collect: no ${file}: run tools/play/run.mjs`);
	const played = readJson(file).scenarios ?? {};
	const clients = new Set();
	const results = {};
	const text = readFileSync(join(root, 'tools', 'play', 'scenarios.json'), 'utf8');
	// (every cause is checked, a failing step or not, so a dead one never waits for its step to fail)
	const links = new Map(Object.entries(causes).flatMap(([key, steps]) => Object.entries(steps).map(([label, list]) => [`${key}\n${label}`, list.map((c) => causeLink(c, sites))])));
	const groups = scenarios.groups.map((name) => ({ name, total: 0, match: 0, failing: [], passing: [] }));
	for (const s of scenarios.scenarios) {
		const group = groups.find((g) => g.name === s.group);
		const where = { path: 'tools/play/scenarios.json', line: scenarioLine(s, text) };
		const run = played[id(s)];
		if (!run) throw new Error(`collect: ${file} has no scenario ${id(s)}: run tools/play/run.mjs on every scenario`);
		group.total++;
		if (run.note) { group.failing.push({ name: s.name, note: run.note, ...where }); continue; }
		let truth;
		if (s.needs === 'r-object') truth = s.steps.map((step) => stepLine(step, SAME_FRAME));
		else {
			const capture = join(root, captureFile(s));
			if (!existsSync(capture)) throw new Error(`collect: no capture ${captureFile(s)}: the scenarios need a capture on a Roblox client (tools/play/README.md)`);
			const taken = readJson(capture);
			const client = CLIENT.exec(taken.studio ?? '')?.[1];
			if (!client) throw new Error(`collect: ${captureFile(s)} does not name the Roblox client it was captured in`);
			clients.add(client);
			truth = taken.lines;
			if (!Array.isArray(truth) || truth.length !== s.steps.length || !s.steps.every((step, k) => typeof truth[k] === 'string' && truth[k].startsWith(`${step.label}: `))) {
				throw new Error(`collect: ${captureFile(s)} does not have scenario ${id(s)}'s steps: capture it again`);
			}
		}
		const lines = run.lines ?? s.steps.map((step, k) => (k === 0 ? stepLine(step, run.error ?? 'nothing read') : null));
		const differ = [];
		for (const [k, step] of s.steps.entries()) {
			if (sameLine(truth[k], lines[k], step.tol)) continue;
			// (a step r-interface play never read has no line to blame on a cause: one it never reached, or where it stopped on an
			// error, never got ready, or has no r-interface play at all)
			const read = Boolean(run.lines) && typeof lines[k] === 'string' && !/^(error |never ready: )/.test(lines[k].slice(step.label.length + 2));
			const shown = read ? (links.get(`${id(s)}\n${step.label}`) ?? []).filter((link) => link.failing).map(({ site, href, label }) => ({ site, href, label })) : [];
			differ.push(shown.length ? [k, lines[k] ?? null, shown] : [k, lines[k] ?? null]);
		}
		const match = s.steps.length - differ.length;
		if (differ.length) group.failing.push({ name: s.name, match, total: s.steps.length, unit: 'steps', ...where });
		else { group.match++; group.passing.push({ name: s.name, ...where }); }
		((results[s.group] ??= {}))[s.name] = { lines: truth, differ };
	}
	const roblox = clients.size ? `Roblox ${[...clients].sort().join(' and ')} client` : 'Roblox client';
	return {
		category: { id: 'play', name: 'Play', match: 'A scenario matches when each of its steps reads as on the client.', roblox, groups: groups.filter((g) => g.total > 0) },
		results,
	};
}

export async function collect(records, { repo, commit, measured = new Date().toISOString(), siblings, sites } = {}) {
	const version = readJson(join(ROOT, 'package.json')).version ?? null;
	const categories = recordedCategories(records);
	const scenarios = loadScenarios();
	const causes = loadCauses(scenarios);
	if (!sites) {
		if (!siblings && Object.keys(causes).length) throw new Error('collect: --siblings (or GITHUB_REPOSITORY_OWNER in CI) is needed to check tools/play/causes.json');
		sites = siblings ? await siblingSites(siblings) : {};
	}
	sites = { ...sites, "r-interface": { categories } };
	const play = playCategory(records, sites, { scenarios, causes });
	categories.push(play.category);
	const data = { schema: 1, engine: 'r-interface', repo, commit, version, measured, categories };
	// (the results file goes with this commit's data alone: build.mjs refuses any other)
	return { data, results: { schema: 1, engine: 'r-interface', commit, categories: { play: play.results } } };
}

async function main(argv) {
	const owner = process.env.GITHUB_REPOSITORY_OWNER;
	const opts = { repo: process.env.GITHUB_REPOSITORY, commit: process.env.GITHUB_SHA, siblings: owner ? `https://${owner.toLowerCase()}.github.io` : undefined };
	for (let i = 0; i < argv.length; i += 2) opts[argv[i].replace(/^--/, '')] = argv[i + 1];
	if (!opts.records || !opts.out || !opts.repo || !opts.commit) throw new Error('usage: collect.mjs --records <dir> --out <parity.json> [--results <results.json>] [--siblings <folder or site>] [--repo <owner/name>] [--commit <sha>]');
	const { data, results } = await collect(opts.records, opts);
	writeFileSync(opts.out, `${JSON.stringify(data, null, '\t')}\n`);
	if (opts.results) writeFileSync(opts.results, `${JSON.stringify(results)}\n`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
	main(process.argv.slice(2)).catch((error) => { console.error(error.message); process.exit(1); });
}
