import { writable } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { runtime } from '../runtime';
import { supportsTun } from '../platform';
import { errorCode } from './errors';
export interface NativeSettings {
	dnsPolicy: {
		enabled: boolean;
		direct: string;
		proxy: string;
		fallback: string[];
		bootstrap: string;
		ipv6: 'auto' | 'ipv4';
	};
	subscriptionTransport: 'direct' | 'proxy' | 'auto';
	networkMode: 'tun' | 'proxy';
	autoConnect: boolean;
	closeToTray: boolean;
	startMinimized: boolean;
	autoStart: boolean;
	dnsServer: string;
	bypassLan: boolean;
	updateIntervalHours: number;
	pingUrl: string;
	autoReconnect: boolean;
	connectionCheck: boolean;
	serverSelection: 'manual' | 'best';
	pingPolicy: 'startup' | 'list' | 'manual';
	notifyDisconnect: boolean;
	notifyReconnect: boolean;
	notifyExpiry: boolean;
	notifyUpdate: boolean;
	appIcon: string;
	autoRouting: boolean;
	coreVersion: string;
}
const defaults: NativeSettings = {
	dnsPolicy: {
		enabled: false,
		direct: 'system',
		proxy: 'https://1.1.1.1/dns-query',
		fallback: [],
		bootstrap: '1.1.1.1',
		ipv6: 'auto',
	},
	subscriptionTransport: 'direct',
	networkMode: 'tun',
	autoConnect: false,
	closeToTray: true,
	startMinimized: false,
	autoStart: false,
	dnsServer: '1.1.1.1',
	bypassLan: true,
	updateIntervalHours: 1,
	pingUrl: 'http://www.google.com/generate_204',
	autoReconnect: true,
	connectionCheck: false,
	serverSelection: 'manual',
	pingPolicy: 'startup',
	notifyDisconnect: false,
	notifyReconnect: false,
	notifyExpiry: false,
	notifyUpdate: false,
	appIcon: 'gold',
	autoRouting: false,
	coreVersion: '',
};
export const nativeSettings = writable<NativeSettings>(defaults);
export const settingsError = writable('');
let current: NativeSettings = defaults;
let saved: NativeSettings = defaults;
nativeSettings.subscribe((value) => {
	current = value;
});
async function loadSettingsWithRetry(): Promise<void> {
	const isTransientStartupError = (error: unknown) =>
		error === 'STARTUP_TIMEOUT' ||
		(typeof error === 'string' &&
			(error.includes('state') || error.includes('manage')));
	for (let attempt = 0; attempt < 30; attempt++) {
		try {
			const value = await Promise.race([
				invoke<NativeSettings>('get_settings'),
				new Promise<never>((_, reject) =>
					setTimeout(() => reject('STARTUP_TIMEOUT'), 1500),
				),
			]);
			saved = value;
			nativeSettings.set(value);
			settingsError.set('');
			return;
		} catch (error) {
			if (!isTransientStartupError(error) || attempt === 29) {
				settingsError.set('unavailable');
				throw error;
			}
			await new Promise((resolve) => setTimeout(resolve, 150));
		}
	}
}
const ready = runtime.isTauri ? loadSettingsWithRetry() : Promise.resolve();
export const settingsReady = ready;
void ready.catch(() => {});
let writes: Promise<void> = Promise.resolve();

export function updateAppIcon(icon: string): Promise<void> {
	const operation = writes.then(async () => {
		await ready;
		await invoke('set_app_icon', { icon });
		saved = { ...saved, appIcon: icon };
		nativeSettings.update((value) => ({ ...value, appIcon: icon }));
	});
	writes = operation.catch(() => {});
	return operation;
}
export function updateNativeSettings(
	patch: Partial<Omit<NativeSettings, 'coreVersion'>>,
): Promise<void> {
	if (!runtime.isTauri) return Promise.resolve();
	const operation = writes.then(async () => {
		await ready;
		const settings = { ...current, ...patch };
		nativeSettings.set(settings);
		try {
			const result = await invoke<NativeSettings>('set_settings', { settings });
			saved = result;
			nativeSettings.set(result);
			settingsError.set('');
		} catch (error) {
			try {
				saved = await invoke<NativeSettings>('get_settings');
			} catch {
				// Use the fallback settings if the native store is unavailable.
			}
			nativeSettings.set(saved);
			settingsError.set(
				errorCode(error) === 'autostartUnavailable'
					? 'autostartUnavailable'
					: 'unavailable',
			);
			throw error;
		}
	});
	writes = operation.catch(() => {});
	return operation;
}

if (!supportsTun)
	void ready
		.then(() => {
			if (current.networkMode === 'tun')
				return updateNativeSettings({ networkMode: 'proxy' });
		})
		.catch(() => {});

export async function resetNetworkSettings(): Promise<void> {
	if (runtime.isTauri) {
		await invoke('reset_network_settings');
	}
}
