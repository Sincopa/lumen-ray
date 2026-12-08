import { invoke } from '@tauri-apps/api/core';
import { runtime } from '../runtime';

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
