export const SUPPORTED_SUBSCRIPTION_PROTOCOLS = [
	'https://',
	'http://',
	'vless://',
	'vmess://',
	'trojan://',
	'ss://',
	'hysteria2://',
	'hy2://',
	'socks://',
	'socks5://',
	'http-proxy://',
] as const;

export type SubscriptionProtocol =
	(typeof SUPPORTED_SUBSCRIPTION_PROTOCOLS)[number];

const PROTOCOL_PREFIX_RE =
	/^(https|http-proxy|http|vless|vmess|trojan|ss|hysteria2|hy2|socks5|socks):\/\//i;

const MULTIPLE_LINKS_RE = /\s+\S+:\/\//;

export interface ParsedSubscriptionInput {
	prefix: string;
	value: string;
	explicitPrefix: boolean;
}

function unwrapQuotes(value: string): string {
	const cleaned = value.replace(/^\uFEFF/, '');
	const trimmed = cleaned.trim();
	if (
		(trimmed.startsWith('"') && trimmed.endsWith('"')) ||
		(trimmed.startsWith("'") && trimmed.endsWith("'")) ||
		(trimmed.startsWith('<') && trimmed.endsWith('>'))
	) {
		return trimmed.slice(1, -1).trim();
	}
	return cleaned;
}

function isRawConfig(value: string): boolean {
	const trimmed = value.trim();
	return (
		trimmed.startsWith('{') ||
		trimmed.startsWith('[') ||
		trimmed.includes('proxies:') ||
		/\r?\n/.test(trimmed) ||
		MULTIPLE_LINKS_RE.test(trimmed)
	);
}

/**
 * Parses live or pasted subscription input into a visual protocol prefix
 * and the remaining input body.
 */
export function parseSubscriptionInput(
	raw: string,
	currentPrefix: string,
	currentExplicit: boolean,
	defaultPrefix: string,
): ParsedSubscriptionInput {
	const unwrapped = unwrapQuotes(raw);
	const leadingTrimmed = unwrapped.trimStart();

	if (!leadingTrimmed) {
		return {
			prefix: defaultPrefix,
			value: '',
			explicitPrefix: false,
		};
	}

	if (isRawConfig(leadingTrimmed)) {
		return {
			prefix: '',
			value: unwrapped,
			explicitPrefix: false,
		};
	}

	const match = PROTOCOL_PREFIX_RE.exec(leadingTrimmed);
	if (match) {
		const prefix = `${match[1].toLowerCase()}://`;
		const value = leadingTrimmed.slice(match[0].length);
		return {
			prefix,
			value,
			explicitPrefix: true,
		};
	}

	return {
		prefix: currentPrefix || defaultPrefix,
		value: unwrapped,
		explicitPrefix: currentExplicit,
	};
}

/**
 * Reconstructs the final subscription source string for import from the
 * visual prefix and input body.
 */
export function buildSubscriptionSource(
	value: string,
	prefix: string,
	explicitPrefix: boolean,
): string {
	const clean = value
		.trim()
		.replace(/^\uFEFF/, '')
		.replace(/^["'<]|["'>]$/g, '')
		.trim();

	if (!clean) return '';

	if (
		clean.includes('://') ||
		clean.startsWith('{') ||
		clean.startsWith('[') ||
		clean.includes('proxies:')
	) {
		return clean;
	}

	if (explicitPrefix && prefix) {
		return `${prefix}${clean}`;
	}

	if (clean.includes('.') && !/\s/.test(clean)) {
		return `${prefix || 'https://'}${clean}`;
	}

	return clean;
}
