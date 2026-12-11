// node --test tools/parity-page/collect.test.mjs: r-interface's collect.mjs, its Play category (tools/play/README.md) and the
// links from a failing step to the cases elsewhere that cause it (tools/play/causes.json): a link to a case its site
// doesn't have stops the collect.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { captureFile, checkCauses, checkScenarios, id, loadCauses, loadScenarios, probeNames, ROOT, rInterfaceEvent, sameLine, clientJob } from '../play/scenarios.mjs';
import { causeLink, playCategory } from './collect.mjs';
import { renderSite, validate, validateResults } from './render.mjs';

// What r-engine's site publishes, cut down: a probe group and a physics group
const rEngine = () => ({
	categories: [
		{ id: 'scripts', name: 'Script API', groups: [{ name: 'Client', total: 3, match: 1, failing: [{ name: 'humanoid_move' }, { name: 'tween_args' }], passing: [{ name: 'lists' }] }] },
		{ id: 'physics', name: 'Physics', groups: [{ name: 'a b', total: 1, match: 1, failing: [], passing: [{ name: 'x' }] }, { name: 'a-b', total: 2, match: 0, failing: [{ name: 'client/walk' }, { name: 'client walk' }] }] },
	],
});
const sites = () => ({ "r-engine": rEngine(), "r-object": { categories: [] }, "r-interface": { categories: [] } });

test('a cause is a link to its case\'s row on its group\'s page, on its own site', () => {
	assert.deepEqual(causeLink({ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'humanoid_move' }, sites()),
		{ site: 'r-engine', href: 'scripts/client/#humanoid_move', label: 'r-engine › Script API › Client › humanoid_move', failing: true });
	// (the group's and the case's folder names are the page's own: unique among their siblings)
	assert.deepEqual(causeLink({ engine: 'r-engine', category: 'physics', group: 'a-b', case: 'client walk' }, sites()),
		{ site: 'r-engine', href: 'physics/a-b-2/#client-walk-2', label: 'r-engine › Physics › a-b › client walk', failing: true });
	assert.equal(causeLink({ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'lists' }, sites()).failing, false);
	assert.deepEqual(causeLink({ engine: 'r-engine', category: 'physics', group: 'a b' }, sites()), { site: 'r-engine', href: 'physics/a-b/', label: 'r-engine › Physics › a b', failing: false });
});

test('a cause its site doesn\'t have is a dead link', () => {
	for (const [cause, what] of [
		[{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'gone' }, /dead link .* r-engine has no case gone in scripts \/ Client/],
		[{ engine: 'r-engine', category: 'scripts', group: 'Server', case: 'x' }, /r-engine has no group Server in scripts/],
		[{ engine: 'r-engine', category: 'networking', group: 'x' }, /r-engine has no category networking/],
		[{ engine: 'r-object', category: 'rendering', group: 'x' }, /r-object has no category rendering/],
	]) assert.throws(() => causeLink(cause, sites()), what);
});

// A scenario kit in a folder of its own: two scenarios of one group, their captures, and what r-interface play read
function kit({ played, causes = {} }) {
	const root = mkdtempSync(join(tmpdir(), 'r-interface-play-collect-'));
	const scenarios = {
		groups: ['Boot', 'Input'],
		scenarios: [
			{ group: 'Boot', name: 'joins', frames: 10, events: [], steps: [{ f: 0, probe: 'character', label: 'spawns' }, { f: 5, probe: 'root', tol: 0.1, label: 'stands' }] },
			{ group: 'Boot', name: 'walks', frames: 10, events: [{ f: 1, key: 'W', down: true }], steps: [{ f: 0, probe: 'humanoid', label: 'walks' }, { f: 2, probe: 'root', label: 'moves' }] },
			{ group: 'Input', name: 'studio', needs: 'studio', frames: 1, events: [], steps: [{ f: 0, probe: 'input', label: 'x' }] },
		],
	};
	mkdirSync(join(root, 'tools', 'play'), { recursive: true });
	writeFileSync(join(root, 'tools', 'play', 'scenarios.json'), JSON.stringify(scenarios, null, '\t'));
	const capture = (s, lines) => {
		mkdirSync(join(root, captureFile(s), '..'), { recursive: true });
		writeFileSync(join(root, captureFile(s)), JSON.stringify({ studio: 'Roblox 0.747.0.7471481 client', lines }));
	};
	capture(scenarios.scenarios[0], ['spawns: R15, a root', 'stands: root at 0.00 3.00 0.00']);
	capture(scenarios.scenarios[1], ['walks: Running', 'moves: root at 0.00 3.00 -1.00']);
	const records = join(root, 'records');
	mkdirSync(records);
	writeFileSync(join(records, 'play.json'), JSON.stringify({ schema: 1, scenarios: played }));
	return { root, records, scenarios, causes };
}

test('Play: a scenario is a case, its steps its results, compared within each step\'s tolerance', () => {
	const { root, records, scenarios, causes } = kit({
		played: {
			'Boot/joins': { lines: ['spawns: R15, a root', 'stands: root at 0.05 3.00 0.00'] },
			'Boot/walks': { lines: ['walks: Running', 'moves: root at 0.00 3.00 0.00'] },
			'Input/studio': { note: 'needs Studio' },
		},
		causes: { 'Boot/walks': { moves: [{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'humanoid_move' }, { engine: 'r-engine', category: 'scripts', group: 'Client', case: 'lists' }], walks: [{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'tween_args' }] } },
	});
	try {
		const { category, results } = playCategory(records, sites(), { scenarios, causes, root });
		assert.equal(category.id, 'play');
		assert.equal(category.roblox, 'Roblox 0.747 client');
		assert.deepEqual(category.groups.map((g) => [g.name, g.match, g.total]), [['Boot', 1, 2], ['Input', 0, 1]]);
		assert.deepEqual(category.groups[0].passing, [{ name: 'joins', path: 'tools/play/scenarios.json', line: 8 }]);
		assert.deepEqual(category.groups[0].failing, [{ name: 'walks', match: 1, total: 2, unit: 'steps', path: 'tools/play/scenarios.json', line: 27 }]);
		assert.deepEqual(category.groups[1].failing, [{ name: 'studio', note: 'needs Studio', path: 'tools/play/scenarios.json', line: 51 }]);
		// (the step that differs names its failing cause, not the one that now matches; the step that matches names none)
		assert.deepEqual(results.Boot.walks, {
			lines: ['walks: Running', 'moves: root at 0.00 3.00 -1.00'],
			differ: [[1, 'moves: root at 0.00 3.00 0.00', [{ site: 'r-engine', href: 'scripts/client/#humanoid_move', label: 'r-engine › Script API › Client › humanoid_move' }]]],
		});
		assert.deepEqual(results.Boot.joins.differ, []);
		// (the page takes it: the data and the results validate, and the step's row links to r-engine's page)
		const data = { schema: 1, engine: 'r-interface', repo: 'o/r', commit: 'c', measured: '2026-12-04T00:00:00Z', categories: [category] };
		const all = { schema: 1, engine: 'r-interface', commit: 'c', categories: { play: results } };
		assert.deepEqual(validate(data), []);
		assert.deepEqual(validateResults(data, all), []);
		const page = renderSite(data, all).find((p) => p.dir === 'play/boot/walks/').html;
		assert.match(page, /<tr class="cause"><td colspan="2">Cause: <a href="..\/..\/..\/..\/r-engine\/scripts\/client\/#humanoid_move">r-engine › Script API › Client › humanoid_move<\/a><\/td><\/tr>/);
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});

test('Play: a dead cause stops the collect even while its step matches, and so does a missing run or capture', () => {
	const played = { 'Boot/joins': { lines: ['spawns: R15, a root', 'stands: root at 0.00 3.00 0.00'] }, 'Boot/walks': { error: 'r-interface play is not built' }, 'Input/studio': { note: 'needs Studio' } };
	const dead = kit({ played, causes: { 'Boot/joins': { spawns: [{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'renamed' }] } } });
	try {
		assert.throws(() => playCategory(dead.records, sites(), dead), /dead link in tools\/play\/causes\.json: r-engine has no case renamed/);
		// (r-interface play missing: the first step says so, the others were never read, and none blames a cause)
		const live = { 'Boot/walks': { walks: [{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'humanoid_move' }], moves: [{ engine: 'r-engine', category: 'scripts', group: 'Client', case: 'humanoid_move' }] } };
		const { results } = playCategory(dead.records, sites(), { ...dead, causes: live });
		assert.deepEqual(results.Boot.walks.differ, [[0, 'walks: r-interface play is not built'], [1, null]]);
		// (a step read names its cause; one where r-interface play stopped on an error doesn't)
		writeFileSync(join(dead.records, 'play.json'), JSON.stringify({ schema: 1, scenarios: { ...played, 'Boot/walks': { lines: ['walks: Sitting', 'moves: error r-interface play exited (1)'] } } }));
		const cause = { site: 'r-engine', href: 'scripts/client/#humanoid_move', label: 'r-engine › Script API › Client › humanoid_move' };
		assert.deepEqual(playCategory(dead.records, sites(), { ...dead, causes: live }).results.Boot.walks.differ, [[0, 'walks: Sitting', [cause]], [1, 'moves: error r-interface play exited (1)']]);
		writeFileSync(join(dead.records, 'play.json'), JSON.stringify({ schema: 1, scenarios: { 'Boot/joins': played['Boot/joins'] } }));
		assert.throws(() => playCategory(dead.records, sites(), { ...dead, causes: {} }), /has no scenario Boot\/walks/);
		writeFileSync(join(dead.records, 'play.json'), JSON.stringify({ schema: 1, scenarios: played }));
		rmSync(join(dead.root, captureFile(dead.scenarios.scenarios[1])));
		assert.throws(() => playCategory(dead.records, sites(), { ...dead, causes: {} }), /no capture data.studio.play.boot.walks\.json/);
	} finally {
		rmSync(dead.root, { recursive: true, force: true });
	}
});

test('causes.json names only scenarios and steps that exist, with well-formed causes', () => {
	const file = loadScenarios();
	assert.deepEqual(checkCauses(loadCauses(file), file), []);
	assert.match(checkCauses({ 'Boot/nope': { x: [{ engine: 'r-engine', category: 'a', group: 'b' }] } }, file).join('\n'), /no scenario Boot\/nope/);
	assert.match(checkCauses({ 'Boot/joins': { nope: [{ engine: 'r-engine', category: 'a', group: 'b' }] } }, file).join('\n'), /has no step "nope"/);
	assert.match(checkCauses({ 'Boot/joins': { 'the place loads': [{ engine: 'xyz', category: 'a', group: 'b' }] } }, file).join('\n'), /bad cause/);
});

test('the scenarios are well formed, each probe exists, and each scenario has a capture of its steps', () => {
	const file = loadScenarios();
	const probes = probeNames();
	assert.ok(probes.has('ready') && probes.has('log') && probes.has('act'));
	for (const s of file.scenarios) {
		if (s.needs === 'r-object') continue;
		const path = join(ROOT, captureFile(s));
		assert.ok(existsSync(path), `no capture for ${id(s)}: ${captureFile(s)}`);
		const capture = JSON.parse(readFileSync(path, 'utf8'));
		assert.match(capture.studio, /^Roblox 0\.747\.\S+ client$/, captureFile(s));
		assert.deepEqual(capture.lines.map((line, k) => line.startsWith(`${s.steps[k].label}: `)), s.steps.map(() => true), captureFile(s));
		// (a capture names no player: the scenarios' probes never read one)
		assert.doesNotMatch(capture.lines.join('\n'), /Player1|UserId|@/, captureFile(s));
	}
	const bad = structuredClone(file);
	bad.scenarios[0].steps[0].probe = 'nope';
	bad.scenarios[1].events.push({ f: 1, key: 'Q', down: true, wheel: 1 });
	bad.scenarios[2].group = 'Elsewhere';
	const problems = checkScenarios(bad, probes).join('\n');
	assert.match(problems, /has no probe nope/);
	assert.match(problems, /bad event/);
	assert.match(problems, /no group Elsewhere/);
});

test('a step matches within its tolerance, word for word', () => {
	assert.ok(sameLine('root at 0.00 3.00 -7.94', 'root at 0.20 3.00 -8.10', 0.3));
	assert.ok(!sameLine('root at 0.00 3.00 -7.94', 'root at 0.40 3.00 -8.10', 0.3));
	assert.ok(!sameLine('Running, moving 0.00', 'Freefall, moving 0.00', 1));
	assert.ok(!sameLine('a 1', 'a 1 2', 5));
	assert.ok(!sameLine('a 1', null));
	assert.ok(sameLine('x', 'x'));
});

test('events go to r-interface play in its session\'s shapes and to a client through VirtualInputManager', () => {
	assert.deepEqual(rInterfaceEvent({ f: 1, mouse: 'down', button: 2, x: 3, y: 4 }), { type: 'down', button: 2, x: 3, y: 4 });
	assert.deepEqual(rInterfaceEvent({ f: 1, wheel: -1, x: 3, y: 4 }), { type: 'wheel', x: 3, y: 4, notches: -1 });
	assert.deepEqual(rInterfaceEvent({ f: 1, touch: 1, state: 'change', x: 3, y: 4 }), { type: 'move', x: 3, y: 4, finger: 1 });
	assert.deepEqual(rInterfaceEvent({ f: 1, button: 'ButtonX', down: true }), { type: 'key', key: 'ButtonX', down: true });
	assert.equal(rInterfaceEvent({ f: 1, pad: 'connect' }), null);
	assert.equal(rInterfaceEvent({ f: 1, act: 'respawn' }), null);
	const job = clientJob(loadScenarios().scenarios.find((s) => s.name === 'gui button'), { clockOn: '-- clock on', clockOff: '-- clock off' });
	assert.match(job, /\{f = 6, mouse = "down", button = 1, x = 140, y = 130\}/);
	assert.match(job, /\{f = 4, probe = "log", label = "the pointer enters the button", args = \{"client", "GUI"\}\}/);
	assert.match(job, /^function Probe\.ready\(\)/m);
	// (the capture's frame clock goes on before the first event and off before the lines are returned)
	assert.ok(job.indexOf('-- clock on') >= 0 && job.indexOf('-- clock on') < job.indexOf('local EVENTS') && job.indexOf('Beat:Disconnect()\n-- clock off') > 0, 'the clock Lua sits around the scenario');
});

test('the CLI writes the data and the results apart', () => {
	const { root, records } = kit({ played: {} });
	try {
		const collect = fileURLToPath(new URL('./collect.mjs', import.meta.url));
		const run = spawnSync(process.execPath, [collect, '--records', records, '--out', join(root, 'parity.json'), '--repo', 'o/r', '--commit', 'c'], { encoding: 'utf8' });
		// (the fixture's records lack the Rust tests' groups: the CLI refuses rather than writing a partial page)
		assert.notEqual(run.status, 0);
		assert.match(run.stderr, /no .*layout-autosize-constraint\.json: run the Rust tests/);
		assert.ok(!existsSync(join(root, 'parity.json')));
	} finally {
		rmSync(root, { recursive: true, force: true });
	}
});
