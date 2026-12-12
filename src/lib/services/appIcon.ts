import { runtime } from '../runtime';
import { errorCode, type ErrorCode } from './errors';
import { nativeSettings, updateAppIcon } from './settings';
import silver from '../../assets/app-icons/silver.png';
import gold from '../../assets/app-icons/gold.png';
import blue from '../../assets/app-icons/blue.png';
import teal from '../../assets/app-icons/teal.png';
import purple from '../../assets/app-icons/purple.png';
import rainbow from '../../assets/app-icons/rainbow.png';

export const APP_ICONS = [
	{ id: 'silver', preview: silver },
	{ id: 'gold', preview: gold },
	{ id: 'blue', preview: blue },
	{ id: 'teal', preview: teal },
	{ id: 'purple', preview: purple },
	{ id: 'rainbow', preview: rainbow },
] as const;

export type AppIconId = (typeof APP_ICONS)[number]['id'];
export const DEFAULT_APP_ICON: AppIconId = 'gold';

const DEMO_KEY = 'lumen.appIcon';

export function isAppIcon(value: unknown): value is AppIconId {
	return APP_ICONS.some((icon) => icon.id === value);
}

export function demoAppIcon(): AppIconId {
	try {
		const stored = localStorage.getItem(DEMO_KEY);
		return isAppIcon(stored) ? stored : DEFAULT_APP_ICON;
	} catch {
		return DEFAULT_APP_ICON;
	}
}

if (!runtime.isTauri)
	nativeSettings.update((value) => ({ ...value, appIcon: demoAppIcon() }));

export async function setAppIcon(icon: AppIconId): Promise<ErrorCode | null> {
	if (!runtime.isTauri) {
		try {
			localStorage.setItem(DEMO_KEY, icon);
		} catch {
			// The preview can run without persistent storage.
		}
		nativeSettings.update((value) => ({ ...value, appIcon: icon }));
		return null;
	}
	try {
		await updateAppIcon(icon);
		return null;
	} catch (cause) {
		return errorCode(cause);
	}
}
