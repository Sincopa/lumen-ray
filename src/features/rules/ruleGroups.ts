import type { Rule } from '../../lib/services/catalog';

export const MIN_GROUP_SIZE = 3;

const SUBSCRIPTION_PRESET = 'subscription:';
export const AUTO_PRESET = 'auto';

export type RuleGroupKind =
	'sites' | 'addresses' | 'auto' | 'geo' | 'applications';

export interface RuleGroup {
	key: string;
	kind: RuleGroupKind;
	subscriptionId: string;
	serverId: string;
	rules: Rule[];
}

export type RuleListItem =
	{ type: 'rule'; rule: Rule } | { type: 'group'; group: RuleGroup };

export function isAddressRule(name: string): boolean {
	const [address, prefix, extra] = name.trim().split('/');
	if (
		extra !== undefined ||
		(prefix !== undefined && !/^\d{1,3}$/.test(prefix))
	)
		return false;
	if (/^\d{1,3}(\.\d{1,3}){3}$/.test(address)) return true;
	return address.includes(':') && /^[0-9a-f:.]+$/i.test(address);
}

function groupOf(rule: Rule): Omit<RuleGroup, 'rules'> | null {
	const matcher = rule.matcher ?? (rule.isDomain ? 'domain' : 'application');
	if (
		matcher === 'geosite' ||
		matcher === 'geoip' ||
		matcher === 'application'
	) {
		const kind = matcher === 'application' ? 'applications' : 'geo';
		return { key: kind, kind, subscriptionId: '', serverId: '' };
	}
	if (rule.presetId === AUTO_PRESET) {
		return {
			key: AUTO_PRESET,
			kind: 'auto',
			subscriptionId: '',
			serverId: '',
		};
	}
	if (!rule.presetId?.startsWith(SUBSCRIPTION_PRESET)) return null;
	if (matcher !== 'domain') return null;
	const kind: RuleGroupKind = isAddressRule(rule.name) ? 'addresses' : 'sites';
	const subscriptionId = rule.presetId.slice(SUBSCRIPTION_PRESET.length);
	return {
		key: `${rule.presetId}|${rule.serverId}|${kind}`,
		kind,
		subscriptionId,
		serverId: rule.serverId,
	};
}

/** @desc Keep each group at the position of its first rule in the ordered list. */
export function groupRules(rules: readonly Rule[]): RuleListItem[] {
	const groups = new Map<string, RuleGroup>();
	for (const rule of rules) {
		const info = groupOf(rule);
		if (!info) continue;
		const group = groups.get(info.key) ?? { ...info, rules: [] };
		group.rules.push(rule);
		groups.set(info.key, group);
	}

	const items: RuleListItem[] = [];
	const shown = new Set<string>();
	for (const rule of rules) {
		const key = groupOf(rule)?.key;
		const group = key ? groups.get(key) : undefined;
		const minimum =
			group?.kind === 'sites' || group?.kind === 'addresses'
				? MIN_GROUP_SIZE
				: 1;
		if (!group || group.rules.length < minimum) {
			items.push({ type: 'rule', rule });
		} else if (!shown.has(group.key)) {
			shown.add(group.key);
			items.push({ type: 'group', group });
		}
	}
	return items;
}

export function groupEnabled(group: RuleGroup): boolean {
	return group.rules.every((rule) => rule.enabled);
}
