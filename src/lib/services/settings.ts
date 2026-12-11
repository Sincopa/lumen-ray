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
	serverSelection: 'manual' | 'best';
	pingPolicy: 'startup' | 'list' | 'manual';
	notifyDisconnect: boolean;
	notifyReconnect: boolean;
	notifyExpiry: boolean;
	notifyUpdate: boolean;
	/** Settings > App appearance; see services/appIcon.ts. */
	appIcon: string;
	/** Sites that do not open move between direct and the VPN. Desktop only. */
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
const ready = runtime.isTauri
	? invoke<NativeSettings>('get_settings')
			.then((value) => {
				saved = value;
				nativeSettings.set(value);
			})
			.catch((error: unknown) => {
				settingsError.set('unavailable');
				throw error;
			})
	: Promise.resolve();
export const settingsReady = ready;
void ready.catch(() => {});
let writes: Promise<void> = Promise.resolve();

/** Icon picks share the settings queue, so an older settings response cannot
 * restore the previous icon after the native window has already changed. */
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
				// The last confirmed snapshot remains the safe local value.
			}
			nativeSettings.set(saved);
			// A Mac app run from its disk image can be fixed by the user.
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

// A saved TUN mode would fail to connect where TUN is unavailable.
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
