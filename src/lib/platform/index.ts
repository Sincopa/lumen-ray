export const isMac =
	typeof navigator !== 'undefined' && navigator.userAgent.includes('Macintosh');

export const isAndroid =
	typeof navigator !== 'undefined' && /\bAndroid\b/.test(navigator.userAgent);

export const supportsTun = !isMac;

export const supportsSystemProxy = !isAndroid;

export const supportsCoreUpdate = !isAndroid;

export const isDesktopWindow = !isAndroid;
