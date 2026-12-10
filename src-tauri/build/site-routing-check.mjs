// Opt-in network diagnostic. Config and credentials remain in a temporary directory.
import { chromium } from '@playwright/test';
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';

const [core, assets, filename, mode, site] = process.argv.slice(2);
const config = JSON.parse(readFileSync(filename, 'utf8'));
const port = config.inbounds.find((i) => i.tag === 'system-proxy').port;
const child = spawn(core, ['run', '-config', 'stdin:'], {
	windowsHide: true,
	env: { ...process.env, XRAY_LOCATION_ASSET: assets },
	stdio: ['pipe', 'pipe', 'pipe'],
});
child.stdin.end(JSON.stringify(config));
let log = '';
for (const stream of [child.stdout, child.stderr])
	stream.on('data', (b) => {
		log += b;
	});
let browser;
try {
	await new Promise((resolve) => setTimeout(resolve, 800));
	browser = await chromium.launch({
		channel: 'msedge',
		headless: true,
		proxy: { server: `http://127.0.0.1:${port}` },
	});
	const page = await browser.newPage();
	const responses = new Map();
	const failures = new Map();
	page.on('response', (r) =>
		responses.set(new URL(r.url()).hostname, r.status()),
	);
	page.on('requestfailed', (r) =>
		failures.set(new URL(r.url()).hostname, r.failure()?.errorText),
	);
	let error = null;
	try {
		await page.goto(site, { waitUntil: 'domcontentloaded', timeout: 45000 });
	} catch (e) {
		error = e.name;
	}
	await page.waitForTimeout(10000);
	console.log(
		JSON.stringify({
			mode,
			title: await page.title(),
			error,
			responses: Object.fromEntries(responses),
			failures: Object.fromEntries(failures),
		}),
	);
} finally {
	await browser?.close();
	child.kill();
	await new Promise((resolve) =>
		child.exitCode !== null ? resolve() : child.once('exit', resolve),
	);
	const routes = new Set();
	for (const line of log.split('\n')) {
		const match = line.match(
			/taking detour \[([^\]]+)\] for \[(?:tcp|udp):([^:\]]+):(\d+)\]/,
		);
		if (match)
			routes.add(
				JSON.stringify({
					host: match[2],
					port: +match[3],
					path: ['direct', 'block', 'dns'].includes(match[1])
						? match[1]
						: 'vpn',
				}),
			);
	}
	console.log(
		JSON.stringify({ mode, routes: [...routes].map((r) => JSON.parse(r)) }),
	);
}
