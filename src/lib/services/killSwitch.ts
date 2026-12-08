import { writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';

/** A program on the kill switch list (Windows; see platform/kill_switch.rs). */
export interface KillSwitchApp {
	path: string;
	name: string;
	/** No version of it is installed; a filter it had stays for this path. */
	missing: boolean;
	icon?: string;
	/** The listed program that started it: Lumen added it as a part of that one. */
	origin?: string;
	/** A version installed after the filters, which Windows does not block yet. */
	unprotected: boolean;
}

/** A program a listed one started that is not a part of it, such as node.exe. */
export interface KillSwitchSuggestion {
	path: string;
	name: string;
	origin: string;
	icon?: string;
}

export interface KillSwitchState {
	enabled: boolean;
	apps: KillSwitchApp[];
	/** Whether Windows holds the filters; absent while nobody could tell. */
	active?: boolean;
	/** Some listed program is `unprotected`. */
	pending: boolean;
	suggestions: KillSwitchSuggestion[];
}

export const killSwitch = writable<KillSwitchState>({
	enabled: false,
	apps: [],
	pending: false,
	suggestions: [],
});
/** A change is waiting for Windows (and possibly its permission prompt). */
export const killSwitchBusy = writable(false);
export const killSwitchError = writable<ErrorCode | ''>('');

let loaded: Promise<void> = Promise.resolve();
/**
 * Counts the starts and ends of changes, so a state read before or during one
 * is not shown after it.
 */
let changes = 0;
let listening = false;

export function loadKillSwitch(): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	// Lumen adds new versions and parts of listed programs by itself.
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

/**
 * Asks the service whether Windows holds the filters: Lumen may not read them
 * itself. Run when the kill switch page opens.
 */
export async function refreshKillSwitchStatus(): Promise<void> {
	if (!runtime.isTauri) return;
	await loaded;
	const asked = changes;
	try {
		const active = await invoke<boolean | null>('get_kill_switch_status');
		if (asked === changes)
			killSwitch.update((state) => ({ ...state, active: active ?? undefined }));
	} catch {
		// Unknown: the page shows no warning.
	}
}

/**
 * The list after the program picker: `current` with what was unticked in it
 * removed and what was ticked added. Lumen may have added programs to the
 * list (`current`) since the picker opened on `start`.
 */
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

/** Saves the switch and its list; Windows gets the new filters first. */
export function saveKillSwitch(
	enabled: boolean,
	apps: string[],
): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	writes = writes.then(async () => {
		changes += 1;
		killSwitchBusy.set(true);
		killSwitchError.set('');
		// The switch moves at once; a refused change puts it back.
		let previous: KillSwitchState | undefined;
		killSwitch.update((state) => {
			previous = state;
			return { ...state, enabled };
		});
		try {
			killSwitch.set(
				await invoke<KillSwitchState>('set_kill_switch', { enabled, apps }),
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

/** Stops suggesting a program; adding it to the list later still works. */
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
