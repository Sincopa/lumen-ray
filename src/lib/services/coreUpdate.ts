import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { writable } from 'svelte/store';
import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';
import { nativeSettings } from './settings';

interface CoreUpdateInfo {
	version: string;
}

type Status =
	'idle' | 'checking' | 'latest' | 'available' | 'installing' | 'error';

export const coreUpdate = (() => {
	const state = writable<{
		status: Status;
		version: string | null;
		error: ErrorCode | null;
	}>({
		status: 'idle',
		version: null,
		error: null,
	});
	let busy = false;
	if (runtime.isTauri) {
		void listen<string>('core://updated', (event) => {
			nativeSettings.update((value) => ({
				...value,
				coreVersion: event.payload,
			}));
			if (!busy) state.set({ status: 'latest', version: null, error: null });
		}).catch(() => {});
	}
	async function check() {
		if (!runtime.isTauri || busy) return;
		busy = true;
		state.update((value) => ({ ...value, status: 'checking', error: null }));
		try {
			const update = await invoke<CoreUpdateInfo | null>('check_core_update');
			state.set({
				status: update ? 'available' : 'latest',
				version: update?.version ?? null,
				error: null,
			});
		} catch (cause) {
			state.update((value) => ({
				...value,
				status: 'error',
				error: errorCode(cause),
			}));
		} finally {
			busy = false;
		}
	}
	async function install() {
		if (!runtime.isTauri || busy) return;
		busy = true;
		state.update((value) => ({ ...value, status: 'installing', error: null }));
		try {
			const version = await invoke<string>('install_core_update');
			nativeSettings.update((value) => ({ ...value, coreVersion: version }));
			state.set({ status: 'latest', version: null, error: null });
		} catch (cause) {
			state.update((value) => ({
				...value,
				status: 'error',
				error: errorCode(cause),
			}));
		} finally {
			busy = false;
		}
	}
	return { state, check, install };
})();
