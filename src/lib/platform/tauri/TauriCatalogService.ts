import { writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
	LatencyProbeTracker,
	mergePreset,
	type Catalog,
	type Rule,
} from '../../services/catalog';

type Optimistic = (catalog: Catalog) => Catalog;

export class TauriCatalogService {
	private readonly probes = new LatencyProbeTracker();
	private confirmed: Catalog = {
		version: 1,
		servers: [],
		subscriptions: [],
		rules: [],
		selectedServerId: null,
		selectedSubscriptionId: null,
		routingMode: 'global',
	};
	private pending: { apply: Optimistic }[] = [];
	private current: Catalog = this.confirmed;
	readonly state = writable(this.current);
	readonly pinging = this.probes.state;
	readonly persistenceError = writable(false);
	private ready: Promise<void> | null = null;
	constructor() {
		void this.ensureReady().catch(() => {});
		void listen<Catalog>('catalog://changed', (event) =>
			this.publish(event.payload),
		);
	}
	private ensureReady(): Promise<void> {
		if (!this.ready) {
			const pending = this.loadWithRetry().catch((error) => {
				if (this.ready === pending) this.ready = null;
				this.persistenceError.set(true);
				throw error;
			});
			this.ready = pending;
		}
		return this.ready;
	}
	private async loadWithRetry(): Promise<void> {
		const isTransientStartupError = (error: unknown) =>
			error === 'STARTUP_TIMEOUT' ||
			(typeof error === 'string' &&
				(error.includes('state') || error.includes('manage')));
		for (let attempt = 0; attempt < 30; attempt++) {
			try {
				const value = await Promise.race([
					invoke<Catalog>('get_catalog'),
					new Promise<never>((_, reject) =>
						setTimeout(() => reject('STARTUP_TIMEOUT'), 1500),
					),
				]);
				this.publish(value);
				return;
			} catch (error) {
				if (!isTransientStartupError(error) || attempt === 29) {
					throw error;
				}
				await new Promise((resolve) => setTimeout(resolve, 150));
			}
		}
	}
	private publish(value: Catalog) {
		const existingLatencies = new Map(
			this.confirmed.servers.map((s) => [s.id, s.latency]),
		);
		const mergedServers = value.servers.map((s) => ({
			...s,
			latency:
				typeof s.latency === 'number'
					? s.latency
					: (existingLatencies.get(s.id) ?? s.latency ?? 'timeout'),
		}));
		this.confirmed = { ...value, servers: mergedServers };
		this.render();
		this.persistenceError.set(false);
	}
	private render() {
		this.current = this.pending.reduce(
			(catalog, change) => change.apply(catalog),
			this.confirmed,
		);
		this.state.set(this.current);
	}
	private async mutate(mutation: object, optimistic?: Optimistic) {
		await this.ensureReady();
		const change = optimistic ? { apply: optimistic } : null;
		if (change) {
			this.pending.push(change);
			this.render();
		}
		const settle = () => {
			if (change) this.pending = this.pending.filter((item) => item !== change);
		};
		try {
			const value = await invoke<Catalog>('mutate_catalog', { mutation });
			settle();
			this.publish(value);
		} catch (error) {
			settle();
			await invoke<Catalog>('get_catalog')
				.then((value) => this.publish(value))
				.catch(() => {
					this.render();
					this.persistenceError.set(true);
				});
			throw error;
		}
	}
	async getServers() {
		await this.ensureReady();
		return this.current.servers;
	}
	async selectServer(id: string) {
		await this.mutate({ kind: 'selectServer', id }, (catalog) => {
			const server = catalog.servers.find((item) => item.id === id);
			return server
				? {
						...catalog,
						selectedServerId: id,
						selectedSubscriptionId: server.subscriptionId,
					}
				: catalog;
		});
	}
	async selectSubscription(id: string) {
		await this.mutate({ kind: 'selectSubscription', id });
	}
	async renameSubscription(id: string, name: string) {
		await this.mutate({ kind: 'renameSubscription', id, name });
	}
	async removeSubscription(id: string) {
		await this.mutate({ kind: 'removeSubscription', id });
	}
	async setRoutingMode(mode: Catalog['routingMode']) {
		await this.mutate({ kind: 'setRoutingMode', mode }, (catalog) => ({
			...catalog,
			routingMode: mode,
		}));
	}
	async saveRule(rule: Rule) {
		await this.saveRules([rule]);
	}
	async saveRules(rules: readonly Rule[]) {
		await this.mutate({ kind: 'saveRules', rules }, (catalog) => {
			const updated = new Map(rules.map((rule) => [rule.id, rule]));
			const existing = catalog.rules.map(
				(rule) => updated.get(rule.id) ?? rule,
			);
			const known = new Set(catalog.rules.map((rule) => rule.id));
			return {
				...catalog,
				rules: [...existing, ...rules.filter((rule) => !known.has(rule.id))],
			};
		});
	}
	async removeRules(ids: Set<string>) {
		const removed = new Set(ids);
		await this.mutate(
			{ kind: 'removeRules', ids: [...removed] },
			(catalog) => ({
				...catalog,
				rules: catalog.rules.filter((rule) => !removed.has(rule.id)),
			}),
		);
	}
	async applyPreset(presetId: string) {
		mergePreset(this.current.rules, presetId);
		await this.mutate({ kind: 'applyPreset', presetId }, (catalog) => ({
			...catalog,
			rules: mergePreset(catalog.rules, presetId),
		}));
	}
	async removePreset(presetId: string) {
		await this.mutate({ kind: 'removePreset', presetId }, (catalog) => ({
			...catalog,
			rules: catalog.rules.filter((rule) => rule.presetId !== presetId),
		}));
	}
	async importSubscription(input: string, name?: string) {
		await this.ensureReady();
		const result = await invoke<{ catalog: Catalog }>('import_subscription', {
			input,
			name,
		});
		this.publish(result.catalog);
	}
	async refreshSubscription(id: string) {
		await this.ensureReady();
		const result = await invoke<{ catalog: Catalog }>('refresh_subscription', {
			id,
		});
		this.publish(result.catalog);
	}
	async getSubscriptionSource(id: string) {
		await this.ensureReady();
		return invoke<string>('get_subscription_source', { id });
	}
	async pingServer(id: string): Promise<number | 'timeout'> {
		return this.probes.track(id, async () => {
			await this.ensureReady();
			const latency = await invoke<number | 'timeout'>('ping_server', { id });
			this.publish({
				...this.confirmed,
				servers: this.confirmed.servers.map((server) =>
					server.id === id ? { ...server, latency } : server,
				),
			});
			return latency;
		});
	}
}
