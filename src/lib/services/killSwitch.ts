import { writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';

export interface KillSwitchApp {
	path: string;
	name: string;
	missing: boolean;
	icon?: string;
	origin?: string;
	unprotected: boolean;
}

export interface KillSwitchSuggestion {
	path: string;
	name: string;
	origin: string;
	icon?: string;
}

export interface GuardStatus {
	state: 'off' | 'allowed' | 'checking' | 'blocked';
	country?: string;
	frozenCount: number;
	lockedCount: number;
}

export interface KillSwitchGuardOptions {
	freezeProcesses?: boolean;
	blockLaunch?: boolean;
	geoCheck?: boolean;
	blockedCountries?: string[];
}

export interface KillSwitchState {
	enabled: boolean;
	apps: KillSwitchApp[];
	active?: boolean;
	pending: boolean;
	suggestions: KillSwitchSuggestion[];
	freezeProcesses: boolean;
	blockLaunch: boolean;
	geoCheck: boolean;
	blockedCountries: string[];
	guard?: GuardStatus;
}

export const killSwitch = writable<KillSwitchState>({
	enabled: false,
	apps: [],
	pending: false,
	suggestions: [],
	freezeProcesses: true,
	blockLaunch: true,
	geoCheck: true,
	blockedCountries: ['RU', 'CN', 'BY', 'IR'],
});
export const killSwitchBusy = writable(false);
export const killSwitchError = writable<ErrorCode | ''>('');

let loaded: Promise<void> = Promise.resolve();
let changes = 0;
let listening = false;

export function loadKillSwitch(): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	if (!listening) {
		listening = true;
		void listen('kill-switch://changed', () => void loadKillSwitch());
	}
	const asked = changes;
	loaded = (async () => {
		try {
			const state = await invoke<KillSwitchState>('get_kill_switch');
			if (asked === changes) killSwitch.set(state);
		} catch (error) {
			killSwitchError.set(errorCode(error));
		}
	})();
	return loaded;
}

export async function refreshKillSwitchStatus(): Promise<void> {
	if (!runtime.isTauri) return;
	await loaded;
	const asked = changes;
	try {
		const status = await invoke<{
			active?: boolean | null;
			guard?: GuardStatus | null;
		}>('get_kill_switch_status');
		if (asked === changes)
			killSwitch.update((state) => ({
				...state,
				active: status.active ?? state.active,
				guard: status.guard ?? state.guard,
			}));
	} catch {
		// Keep the last confirmed guard state.
	}
}

export function mergePicked(
	start: string[],
	picked: string[],
	current: string[],
): string[] {
	const removed = start.filter((path) => !picked.includes(path));
	return [
		...current.filter((path) => !removed.includes(path)),
		...picked.filter((path) => !current.includes(path)),
	];
}

let writes: Promise<void> = Promise.resolve();

export function saveKillSwitch(
	enabled: boolean,
	apps: string[],
	options?: KillSwitchGuardOptions,
): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	writes = writes.then(async () => {
		changes += 1;
		killSwitchBusy.set(true);
		killSwitchError.set('');
		let previous: KillSwitchState | undefined;
		killSwitch.update((state) => {
			previous = state;
			return {
				...state,
				enabled,
				...(options?.freezeProcesses !== undefined
					? { freezeProcesses: options.freezeProcesses }
					: {}),
				...(options?.blockLaunch !== undefined
					? { blockLaunch: options.blockLaunch }
					: {}),
				...(options?.geoCheck !== undefined
					? { geoCheck: options.geoCheck }
					: {}),
				...(options?.blockedCountries !== undefined
					? { blockedCountries: options.blockedCountries }
					: {}),
			};
		});
		try {
			killSwitch.set(
				await invoke<KillSwitchState>('set_kill_switch', {
					enabled,
					apps,
					freezeProcesses: options?.freezeProcesses,
					blockLaunch: options?.blockLaunch,
					geoCheck: options?.geoCheck,
					blockedCountries: options?.blockedCountries,
				}),
			);
		} catch (error) {
			if (previous) killSwitch.set(previous);
			killSwitchError.set(errorCode(error));
		} finally {
			changes += 1;
			killSwitchBusy.set(false);
		}
	});
	return writes;
}

export function emergencyUnlockKillSwitch(): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	writes = writes.then(async () => {
		changes += 1;
		killSwitchBusy.set(true);
		killSwitchError.set('');
		try {
			killSwitch.set(
				await invoke<KillSwitchState>('emergency_unlock_kill_switch'),
			);
		} catch (error) {
			killSwitchError.set(errorCode(error));
		} finally {
			changes += 1;
			killSwitchBusy.set(false);
		}
	});
	return writes;
}

export function dismissKillSwitchSuggestion(path: string): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	writes = writes.then(async () => {
		changes += 1;
		killSwitchError.set('');
		try {
			killSwitch.set(
				await invoke<KillSwitchState>('dismiss_kill_switch_suggestion', {
					path,
				}),
			);
		} catch (error) {
			killSwitchError.set(errorCode(error));
		} finally {
			changes += 1;
		}
	});
	return writes;
}
