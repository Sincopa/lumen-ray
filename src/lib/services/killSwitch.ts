import { writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';

/** A program on the kill switch list (Windows; see platform/kill_switch.rs). */
export interface KillSwitchApp {
	path: string;
	name: string;
	/** The file is gone; it has no filter until it is added again. */
	missing: boolean;
	icon?: string;
}

export interface KillSwitchState {
	enabled: boolean;
	apps: KillSwitchApp[];
	/** Whether Windows holds the filters; absent when Lumen may not read them. */
	active?: boolean;
}

export const killSwitch = writable<KillSwitchState>({
	enabled: false,
	apps: [],
});
/** A change is waiting for Windows (and possibly its permission prompt). */
export const killSwitchBusy = writable(false);
export const killSwitchError = writable<ErrorCode | ''>('');

export async function loadKillSwitch(): Promise<void> {
	if (!runtime.isTauri) return;
	try {
		killSwitch.set(await invoke<KillSwitchState>('get_kill_switch'));
	} catch (error) {
		killSwitchError.set(errorCode(error));
	}
}

let writes: Promise<void> = Promise.resolve();

/** Saves the switch and its list; Windows gets the new filters first. */
export function saveKillSwitch(
	enabled: boolean,
	apps: string[],
): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	writes = writes.then(async () => {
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
			killSwitchBusy.set(false);
		}
	});
	return writes;
}
