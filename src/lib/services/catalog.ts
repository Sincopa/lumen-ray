import { writable } from 'svelte/store';
import { ServiceError } from './errors';

export interface Server {
	name?: string;
	id: string;
	subscriptionId: string;
	countryCode: string;
	nameKey: string;
	protocol: string;
	latency: number | 'timeout';
}

export interface Subscription {
	id: string;
	name: string;
	updatedAt: number;
	status?: 'active' | 'expired';
	daysRemaining?: number | string;
	traffic?: string;
	updatedMinutesAgo?: number;
	skipped?: number;
}

export type RuleMatcher =
	'domain' | 'application' | 'geosite' | 'geoip' | 'final';

export interface Rule {
	id: string;
	name: string;
	matcher?: RuleMatcher;
	isDomain?: boolean;
	serverId: string;
	enabled: boolean;
	presetId?: string;
}

export function mergePreset(rules: readonly Rule[], presetId: string): Rule[] {
	const targetServer = 'subscription';
	let rulesToCreate: Array<{
		matcher: RuleMatcher;
		name: string;
		serverId: string;
	}>;
	const russian: typeof rulesToCreate = [
		{ matcher: 'geoip', name: 'private', serverId: 'direct' },
		{ matcher: 'geosite', name: 'category-ru', serverId: 'direct' },
		{
			matcher: 'geosite',
			name: 'ru-available-only-inside',
			serverId: 'direct',
		},
		{ matcher: 'geoip', name: 'ru', serverId: 'direct' },
	];
	const blocked: typeof rulesToCreate = [
		{ matcher: 'geosite', name: 'ru-blocked', serverId: targetServer },
		{ matcher: 'geoip', name: 'ru-blocked', serverId: targetServer },
		{ matcher: 'geoip', name: 'ru-blocked-community', serverId: targetServer },
	];
	if (presetId === 'russia-optimized') {
		rulesToCreate = [
			...russian,
			...blocked,
			{
				matcher: 'application',
				name: 'Discord.exe',
				serverId: targetServer,
			},
		];
	} else if (presetId === 'bypass-blocking') {
		rulesToCreate = blocked;
	} else if (presetId === 'russia-direct') {
		rulesToCreate = russian;
	} else {
		throw new ServiceError('invalidRule');
	}
	if (presetId === 'russia-optimized' || presetId === 'bypass-blocking') {
		rulesToCreate.push(
			{ matcher: 'geosite', name: 'youtube', serverId: targetServer },
			{ matcher: 'geosite', name: 'discord', serverId: targetServer },
			{ matcher: 'geosite', name: 'telegram', serverId: targetServer },
			{ matcher: 'geoip', name: 'telegram', serverId: targetServer },
			{ matcher: 'geosite', name: 'category-ai-!cn', serverId: targetServer },
		);
	}
	const customRules = rules.filter((rule) => rule.presetId !== presetId);
	const newPresetRules: Rule[] = rulesToCreate.map((rule) => ({
		id: `${presetId}-${rule.matcher}-${rule.name}`,
		name: rule.name,
		matcher: rule.matcher,
		isDomain: rule.matcher === 'domain',
		serverId: rule.serverId,
		enabled: true,
		presetId,
	}));
	return orderedRules([...customRules, ...newPresetRules]);
}

export function orderedRules(rules: readonly Rule[]): Rule[] {
	const key = (r: Rule): [number, number, string] => {
		const preset = r.presetId;
		const builtin = [
			'russia-optimized',
			'bypass-blocking',
			'russia-direct',
		].includes(preset ?? '');
		const broad = r.name === 'ru-blocked' || r.name === 'ru-blocked-community';
		const vpnApplication =
			r.matcher === 'application' &&
			r.serverId !== 'direct' &&
			r.serverId !== 'block';
		const rank =
			r.matcher === 'final'
				? 11
				: !preset
					? 0
					: preset.startsWith('subscription:')
						? 1
						: preset === 'auto'
							? 2
							: !builtin
								? 10
								: vpnApplication ||
									  (r.matcher === 'geoip' && r.name === 'private')
									? 3
									: r.matcher === 'geosite' && r.serverId === 'direct'
										? 4
										: r.matcher === 'geoip' && r.serverId === 'direct'
											? 5
											: r.matcher === 'geosite'
												? broad
													? 7
													: 6
												: r.serverId !== 'direct'
													? broad
														? 9
														: 8
													: 10;
		const presetFinal = r.matcher === 'final' && preset ? 1 : 0;
		return [rank, presetFinal, builtin ? r.id : ''];
	};
	return [...rules].sort((a, b) => {
		const [ar, af, ai] = key(a),
			[br, bf, bi] = key(b);
		return ar - br || af - bf || (ai < bi ? -1 : ai > bi ? 1 : 0);
	});
}

export interface Catalog {
	version: 1;
	servers: Server[];
	subscriptions: Subscription[];
	rules: Rule[];
	selectedServerId: string | null;
	selectedSubscriptionId?: string | null;
	selectedServers?: Record<string, string>;
	routingMode: 'global' | 'rules';
}

export interface StoragePort {
	getItem(key: string): string | null;
	setItem(key: string, value: string): void;
}

const key = 'lumen_catalog_v1';

export class LatencyProbeTracker {
	private readonly active = new Map<string, number>();
	readonly state = writable<ReadonlySet<string>>(new Set());

	/**
	 * Keep the server busy until its last overlapping probe settles.
	 * @param id - Server ID shared by individual and batch probes.
	 * @param operation - Starts one probe when invoked.
	 * @returns The probe result. Rejections propagate after the counter is released.
	 */
	async track<T>(id: string, operation: () => Promise<T>): Promise<T> {
		this.active.set(id, (this.active.get(id) ?? 0) + 1);
		this.publish();
		try {
			return await operation();
		} finally {
			const remaining = (this.active.get(id) ?? 1) - 1;
			if (remaining > 0) this.active.set(id, remaining);
			else this.active.delete(id);
			this.publish();
		}
	}

	private publish() {
		this.state.set(new Set(this.active.keys()));
	}
}

export function initialCatalog(): Catalog {
	return {
		version: 1,
		subscriptions: [
			{
				id: 'demo',
				name: 'Demo subscription',
				updatedAt: 0,
			},
		],
		servers: ['fi', 'nl', 'de', 'se', 'us', 'gb', 'jp'].map(
			(countryCode, i) => ({
				id: `demo-${countryCode}`,
				subscriptionId: 'demo',
				countryCode,
				nameKey: countryCode,
				protocol: 'VLESS',
				latency: 32 + i * 12,
			}),
		),
		rules: [],
		selectedServerId: 'demo-fi',
		selectedSubscriptionId: 'demo',
		routingMode: 'global',
	};
}

export function validCatalog(value: unknown): value is Catalog {
	if (!value || typeof value !== 'object') {
		return false;
	}

	const c = value as Catalog;

	if (
		c.version !== 1 ||
		!Array.isArray(c.servers) ||
		!Array.isArray(c.subscriptions) ||
		!Array.isArray(c.rules)
	) {
		return false;
	}

	if (!['global', 'rules'].includes(c.routingMode)) {
		return false;
	}

	const subscriptionsValid = c.subscriptions.every(
		(s) =>
			s &&
			typeof s.id === 'string' &&
			typeof s.name === 'string' &&
			Number.isFinite(s.updatedAt),
	);
	if (!subscriptionsValid) {
		return false;
	}

	const subscriptionIds = new Set(c.subscriptions.map((s) => s.id));
	const serversValid = c.servers.every(
		(s) =>
			s &&
			typeof s.id === 'string' &&
			subscriptionIds.has(s.subscriptionId) &&
			typeof s.countryCode === 'string' &&
			typeof s.protocol === 'string' &&
			(s.latency === 'timeout' || Number.isFinite(s.latency)),
	);
	if (!serversValid) {
		return false;
	}

	const serverIds = new Set(c.servers.map((s) => s.id));
	if (
		serverIds.size !== c.servers.length ||
		subscriptionIds.size !== c.subscriptions.length
	) {
		return false;
	}

	if (c.selectedServerId !== null && !serverIds.has(c.selectedServerId)) {
		return false;
	}

	return c.rules.every(
		(r) =>
			r &&
			typeof r.id === 'string' &&
			typeof r.name === 'string' &&
			typeof r.enabled === 'boolean' &&
			(typeof r.isDomain === 'boolean' ||
				(typeof r.matcher === 'string' &&
					['domain', 'application', 'geosite', 'geoip', 'final'].includes(
						r.matcher,
					))) &&
			(r.serverId === 'direct' ||
				r.serverId === 'block' ||
				r.serverId === 'subscription' ||
				subscriptionIds.has(r.serverId) ||
				serverIds.has(r.serverId)),
	);
}

/**
 * Check the input format before submitting it to the native importer.
 * @param input - Subscription URL, server links or pasted configuration.
 * @throws {ServiceError} If the cleaned input is empty, exceeds 65,536 UTF-16
 * code units or has an unrecognized format.
 */
export function validateSubscription(input: string): void {
	const sanitized = input
		.trim()
		.replace(/^\uFEFF/, '')
		.replace(/^["'<]|["'>]$/g, '')
		.trim();

	if (!sanitized || sanitized.length > 65536) {
		throw new ServiceError('invalidSubscription');
	}

	const urlCandidate =
		!sanitized.includes('://') &&
		!sanitized.startsWith('{') &&
		!sanitized.startsWith('[') &&
		!sanitized.includes('proxies:') &&
		sanitized.includes('.') &&
		sanitized.includes('/') &&
		!sanitized.includes(' ')
			? `https://${sanitized}`
			: sanitized;

	try {
		const url = new URL(urlCandidate);
		if (
			(url.protocol === 'https:' || url.protocol === 'http:') &&
			url.hostname &&
			!url.username &&
			!url.password
		) {
			return;
		}
		if (
			[
				'vless:',
				'vmess:',
				'trojan:',
				'ss:',
				'hysteria2:',
				'hy2:',
				'socks:',
				'socks5:',
				'http-proxy:',
			].includes(url.protocol) &&
			url.host
		) {
			return;
		}
	} catch {
		// Try a list of links when the input is not a single URL.
	}

	const lines = sanitized
		.split(/\r?\n/)
		.map((l) => l.trim())
		.filter((l) => l.length > 0 && !l.startsWith('#'));

	if (
		lines.length > 0 &&
		lines.every((line) =>
			/^(vless|vmess|trojan|ss|hysteria2|hy2|socks|socks5|http-proxy):\/\/\S+$/i.test(
				line,
			),
		)
	) {
		return;
	}

	if (sanitized.includes('proxies:')) {
		return;
	}

	try {
		const normalized = sanitized.replace(/-/g, '+').replace(/_/g, '/');
		const padded = normalized.padEnd(
			normalized.length + ((4 - (normalized.length % 4)) % 4),
			'=',
		);
		const decoded = atob(padded).trim();
		if (
			decoded &&
			decoded
				.split(/\r?\n/)
				.map((l) => l.trim())
				.filter((l) => l.length > 0 && !l.startsWith('#'))
				.every((line) =>
					/^(vless|vmess|trojan|ss|hysteria2|hy2|socks|socks5|http-proxy):\/\/\S+$/i.test(
						line,
					),
				)
		) {
			return;
		}
	} catch {
		// Report malformed Base64 as an invalid subscription.
	}

	throw new ServiceError('invalidSubscription');
}

/**
 * Remove a database prefix and validate the remaining category name.
 * @param input - A bare category or a prefixed rule.
 * @param expectedKind - Omit to accept either database prefix.
 * @returns The trimmed tag with its original capitalization.
 * @throws {ServiceError} If the prefix conflicts with the database or the tag is invalid.
 * @example
 * normalizeGeoTag('geoip:DE', 'geoip'); // 'DE'
 */
export function normalizeGeoTag(
	input: string,
	expectedKind?: 'geosite' | 'geoip',
): string {
	let tag = input.trim();
	const lower = tag.toLowerCase();
	if (expectedKind === 'geosite') {
		if (lower.startsWith('geoip:')) throw new ServiceError('invalidRule');
		if (lower.startsWith('geosite:')) tag = tag.slice('geosite:'.length).trim();
	} else if (expectedKind === 'geoip') {
		if (lower.startsWith('geosite:')) throw new ServiceError('invalidRule');
		if (lower.startsWith('geoip:')) tag = tag.slice('geoip:'.length).trim();
	} else {
		if (lower.startsWith('geosite:')) tag = tag.slice('geosite:'.length).trim();
		else if (lower.startsWith('geoip:'))
			tag = tag.slice('geoip:'.length).trim();
	}
	if (
		!/^[a-zA-Z0-9_\-!@]+$/.test(tag) ||
		tag.length === 0 ||
		tag.length > 128
	) {
		throw new ServiceError('invalidRule');
	}
	return tag;
}

export class CatalogService {
	private current: Catalog;
	private readonly subscriptionSources = new Map<string, string>();
	private readonly probes = new LatencyProbeTracker();
	private indexedServers: Server[] | undefined;
	private serverIndex = new Map<string, Server>();
	readonly state;
	readonly pinging = this.probes.state;
	readonly persistenceError = writable(false);

	constructor(private storage?: StoragePort) {
		this.current = initialCatalog();

		try {
			const saved =
				this.storage?.getItem(key) ?? this.storage?.getItem('misc_catalog_v1');
			if (saved) {
				const parsed: unknown = JSON.parse(saved);
				if (validCatalog(parsed)) {
					this.current = parsed;
				} else {
					this.persistenceError.set(true);
				}
			}
		} catch {
			this.persistenceError.set(true);
		}

		this.state = writable(this.current);
	}

	private commit(next: Catalog) {
		try {
			this.storage?.setItem(key, JSON.stringify(next));
			this.persistenceError.set(false);
		} catch {
			throw new ServiceError('storage');
		}
		this.current = next;
		this.state.set(next);
	}

	private get serversById(): ReadonlyMap<string, Server> {
		if (this.indexedServers !== this.current.servers) {
			this.serverIndex = new Map(
				this.current.servers.map((server) => [server.id, server]),
			);
			this.indexedServers = this.current.servers;
		}
		return this.serverIndex;
	}

	async getServers() {
		return this.current.servers.map((s) => ({ ...s }));
	}

	async selectServer(id: string) {
		const server = this.serversById.get(id);
		if (!server) {
			throw new ServiceError('invalidServer');
		}
		const selectedServers = {
			...(this.current.selectedServers ?? {}),
			[server.subscriptionId]: id,
		};
		this.commit({
			...this.current,
			selectedServerId: id,
			selectedSubscriptionId: server.subscriptionId,
			selectedServers,
		});
	}

	selectSubscription(id: string) {
		if (!this.current.subscriptions.some((s) => s.id === id)) {
			throw new ServiceError('invalidSubscription');
		}
		const rememberedId = this.current.selectedServers?.[id];
		const rememberedServer = rememberedId
			? this.current.servers.find(
					(s) => s.subscriptionId === id && s.id === rememberedId,
				)
			: undefined;
		const matchingServer =
			rememberedServer ??
			this.current.servers.find((s) => s.subscriptionId === id);
		const selectedServers = matchingServer
			? { ...(this.current.selectedServers ?? {}), [id]: matchingServer.id }
			: this.current.selectedServers;
		this.commit({
			...this.current,
			selectedSubscriptionId: id,
			selectedServerId: matchingServer
				? matchingServer.id
				: this.current.selectedServerId,
			selectedServers,
		});
	}

	async pingServer(id: string) {
		const server = this.serversById.get(id);
		if (!server) {
			throw new ServiceError('invalidServer');
		}
		return this.probes.track(id, async () => {
			await new Promise((resolve) => setTimeout(resolve, 500));
			return server.latency;
		});
	}

	async importSubscription(input: string, name?: string) {
		validateSubscription(input);
		const resolvedName =
			name?.trim() ||
			(() => {
				try {
					return new URL(input.trim()).hostname.replace(/^www\./, '');
				} catch {
					return 'Subscription';
				}
			})();
		if (!resolvedName || resolvedName.length > 80) {
			throw new ServiceError('invalidSubscription');
		}

		const id = crypto.randomUUID();
		const server: Server = {
			id: `${id}-fi`,
			subscriptionId: id,
			countryCode: 'fi',
			nameKey: 'fi',
			protocol: 'VLESS',
			latency: 52,
		};

		this.commit({
			...this.current,
			subscriptions: [
				...this.current.subscriptions,
				{ id, name: resolvedName, updatedAt: Date.now() },
			],
			servers: [...this.current.servers, server],
			selectedSubscriptionId: id,
			selectedServerId: server.id,
		});
		this.subscriptionSources.set(id, input.trim());
	}

	async refreshSubscription(id: string) {
		if (!this.current.subscriptions.some((s) => s.id === id)) {
			throw new ServiceError('invalidSubscription');
		}
		await new Promise((resolve) => setTimeout(resolve, 250));
		this.commit({
			...this.current,
			subscriptions: this.current.subscriptions.map((s) =>
				s.id === id ? { ...s, updatedAt: Date.now() } : s,
			),
		});
	}

	async getSubscriptionSource(id: string) {
		const source = this.subscriptionSources.get(id);
		if (!source) {
			throw new ServiceError('invalidSubscription');
		}
		return source;
	}

	renameSubscription(id: string, name: string) {
		if (!name.trim() || name.length > 80) {
			throw new ServiceError('invalidSubscription');
		}
		this.commit({
			...this.current,
			subscriptions: this.current.subscriptions.map((s) =>
				s.id === id ? { ...s, name: name.trim() } : s,
			),
		});
	}

	removeSubscription(id: string) {
		const servers = this.current.servers.filter((s) => s.subscriptionId !== id);
		const serverIds = new Set(servers.map((s) => s.id));
		const remainingSubs = this.current.subscriptions.filter((s) => s.id !== id);
		this.commit({
			...this.current,
			subscriptions: remainingSubs,
			servers,
			rules: this.current.rules.filter(
				(r) =>
					r.presetId !== `subscription:${id}` &&
					(r.serverId === 'direct' ||
						serverIds.has(r.serverId) ||
						(r.serverId === 'subscription' && remainingSubs.length > 0) ||
						remainingSubs.some((s) => s.id === r.serverId)),
			),
			selectedSubscriptionId:
				this.current.selectedSubscriptionId === id
					? (remainingSubs[0]?.id ?? null)
					: this.current.selectedSubscriptionId,
			selectedServerId:
				this.current.selectedServerId !== null &&
				serverIds.has(this.current.selectedServerId)
					? this.current.selectedServerId
					: (servers[0]?.id ?? null),
		});
		this.subscriptionSources.delete(id);
	}

	setRoutingMode(routingMode: Catalog['routingMode']) {
		this.commit({ ...this.current, routingMode });
	}

	private validateRule(rule: Rule): Rule {
		const rawName = rule.name.trim();
		let matcher: RuleMatcher;
		if (
			rule.matcher === 'geosite' ||
			rule.matcher === 'geoip' ||
			rule.matcher === 'final'
		) {
			matcher = rule.matcher;
		} else if (rule.isDomain !== undefined) {
			matcher = rule.isDomain ? 'domain' : 'application';
		} else {
			matcher = rule.matcher ?? 'application';
		}
		let valid = false;
		let normalizedName = rawName;

		if (matcher === 'domain') {
			valid =
				/^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,63}$/i.test(rawName) ||
				/^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}(?:\/\d{1,2})?$/.test(rawName);
		} else if (matcher === 'application') {
			valid = /^[^<>:"\\|?*\r\n]+$/i.test(rawName) && rawName.length > 0;
		} else if (matcher === 'geosite' || matcher === 'geoip') {
			try {
				normalizedName = normalizeGeoTag(rawName, matcher);
				valid = true;
			} catch {
				valid = false;
			}
		} else if (matcher === 'final') {
			normalizedName = 'match';
			valid = true;
		}

		const isSpecial =
			rule.serverId === 'direct' ||
			rule.serverId === 'block' ||
			rule.serverId === 'subscription' ||
			this.current.subscriptions.some((s) => s.id === rule.serverId);

		if (
			!valid ||
			normalizedName.length > 253 ||
			(!isSpecial && !this.serversById.has(rule.serverId))
		) {
			throw new ServiceError('invalidRule');
		}

		return {
			...rule,
			name: normalizedName,
			matcher,
			isDomain: matcher === 'domain',
		};
	}

	async applyPreset(presetId: string) {
		if (
			['russia-optimized', 'bypass-blocking'].includes(presetId) &&
			!this.current.subscriptions.length &&
			!this.current.servers.length
		) {
			throw new ServiceError('invalidServer');
		}
		this.commit({
			...this.current,
			rules: mergePreset(this.current.rules, presetId),
		});
	}

	async removePreset(presetId: string) {
		this.commit({
			...this.current,
			rules: this.current.rules.filter((r) => r.presetId !== presetId),
		});
	}

	saveRule(rule: Rule) {
		this.saveRules([rule]);
	}

	saveRules(rules: readonly Rule[]) {
		if (rules.length === 0) return;
		const updates = new Map<string, Rule>();
		for (const rule of rules) {
			updates.set(rule.id, this.validateRule(rule));
		}
		const existingIds = new Set(this.current.rules.map((rule) => rule.id));
		const next = this.current.rules.map((rule) => updates.get(rule.id) ?? rule);
		for (const [id, rule] of updates) {
			if (!existingIds.has(id)) next.push(rule);
		}
		this.commit({ ...this.current, rules: orderedRules(next) });
	}

	removeRules(ids: Set<string>) {
		this.commit({
			...this.current,
			rules: this.current.rules.filter((r) => !ids.has(r.id)),
		});
	}
}
