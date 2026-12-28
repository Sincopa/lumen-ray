import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { writable } from 'svelte/store';
import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';

export interface GeoDatabaseInfo {
	version: string;
	source: string;
	updatedAt: number;
	status: string;
	geoipSize: number;
	geositeSize: number;
	valid: boolean;
	error: string | null;
}

export interface GeoUpdateCheck {
	currentVersion: string;
	latestVersion: string;
	updateAvailable: boolean;
	valid: boolean;
}

export type GeoUpdateStatus =
	'idle' | 'checking' | 'latest' | 'available' | 'downloading' | 'error';

export interface GeoUpdateState {
	info: GeoDatabaseInfo | null;
	status: GeoUpdateStatus;
	latestVersion: string | null;
	progress: number | null;
	error: ErrorCode | null;
}

export async function getGeoDatabaseInfo(): Promise<GeoDatabaseInfo> {
	if (!runtime.isTauri) {
		return {
			version: '202612080432',
			source: 'runetfreedom/russia-v2ray-rules-dat',
			updatedAt: Date.now(),
			status: 'ready',
			geoipSize: 18203327,
			geositeSize: 10530125,
			valid: true,
			error: null,
		};
	}
	return invoke<GeoDatabaseInfo>('get_geo_database_info');
}

export async function checkGeoUpdate(): Promise<GeoUpdateCheck> {
	if (!runtime.isTauri) {
		return {
			currentVersion: '202612080432',
			latestVersion: '202612080432',
			updateAvailable: false,
			valid: true,
		};
	}
	return invoke<GeoUpdateCheck>('check_geo_update');
}

export async function updateGeoDatabases(): Promise<GeoDatabaseInfo> {
	if (!runtime.isTauri) {
		return {
			version: '202612080432',
			source: 'runetfreedom/russia-v2ray-rules-dat',
			updatedAt: Date.now(),
			status: 'ready',
			geoipSize: 18203327,
			geositeSize: 10530125,
			valid: true,
			error: null,
		};
	}
	return invoke<GeoDatabaseInfo>('update_geo_databases');
}

function geoErrorCode(cause: unknown, currentlyValid: boolean): ErrorCode {
	const raw =
		typeof cause === 'object' && cause !== null && 'code' in cause
			? String((cause as { code: unknown }).code)
			: null;
	if (raw === 'GEO_UPDATE_FAILED' && currentlyValid) {
		return 'updateFailed';
	}
	if (raw === 'GEO_UPDATE_BUSY') {
		return 'busy';
	}
	return errorCode(cause);
}

export const geoUpdate = (() => {
	const state = writable<GeoUpdateState>({
		info: null,
		status: 'idle',
		latestVersion: null,
		progress: null,
		error: null,
	});
	let busy = false;
	let currentValid = false;

	async function loadInfo() {
		try {
			const info = await getGeoDatabaseInfo();
			currentValid = info.valid;
			state.update((value) => ({
				...value,
				info,
				error: !info.valid ? 'geoDataMissing' : value.error,
			}));
		} catch {
			state.update((value) => ({ ...value, error: 'geoDataMissing' }));
		}
	}

	async function check() {
		if (busy) return;
		busy = true;
		state.update((value) => ({
			...value,
			status: 'checking',
			error: null,
			progress: null,
		}));
		try {
			const result = await checkGeoUpdate();
			currentValid = result.valid;
			state.update((value) => ({
				...value,
				status: result.updateAvailable ? 'available' : 'latest',
				latestVersion: result.latestVersion,
				progress: null,
				error: !result.valid ? 'geoDataMissing' : null,
			}));
		} catch (cause) {
			state.update((value) => ({
				...value,
				status: 'error',
				progress: null,
				error: geoErrorCode(cause, currentValid),
			}));
		} finally {
			busy = false;
		}
	}

	async function install() {
		if (busy) return;
		busy = true;
		state.update((value) => ({
			...value,
			status: 'downloading',
			progress: 0,
			error: null,
		}));
		const unlisten = runtime.isTauri
			? await listen<[number, number]>(
					'geo-update-progress',
					({ payload: [downloaded, total] }) => {
						state.update((value) => ({
							...value,
							progress: total > 0 ? Math.min(1, downloaded / total) : null,
						}));
					},
				).catch(() => null)
			: null;
		try {
			const info = await updateGeoDatabases();
			currentValid = info.valid;
			state.update((value) => ({
				...value,
				info,
				status: info.valid ? 'latest' : 'error',
				latestVersion: info.version,
				progress: null,
				error: info.valid ? null : 'geoDataMissing',
			}));
		} catch (cause) {
			state.update((value) => ({
				...value,
				status: 'error',
				progress: null,
				error: geoErrorCode(cause, currentValid),
			}));
		} finally {
			unlisten?.();
			busy = false;
		}
	}

	return { state, loadInfo, check, install };
})();
