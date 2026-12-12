import type { Rule, RuleMatcher } from '../../lib/services/catalog';

export function ruleMatcherOf(rule: Rule): RuleMatcher {
	return rule.matcher ?? (rule.isDomain ? 'domain' : 'application');
}

export function formatRuleDisplayName(name: string): string {
	const bundle = /([^/]+)\.app\/$/.exec(name);
	if (bundle) return bundle[1];
	if (name.includes('\\') || name.includes('/')) {
		const parts = name.split(/[\\/]/);
		return parts[parts.length - 1] || name;
	}
	return name;
}
