<script lang="ts">
	import type { Rule, RuleMatcher } from '../../../lib/services/catalog';
	import { t } from '../../../lib/i18n';
	import { formatRuleDisplayName } from '../ruleDisplay';

	interface Props {
		rule: Rule;
		matcher: RuleMatcher;
		serverName: string;
		subscriptionName?: string;
		/** A rule inside an opened group: text only, no icon. */
		nested?: boolean;
		onEdit: () => void;
	}
	let {
		rule,
		matcher,
		serverName,
		subscriptionName,
		nested = false,
		onEdit,
	}: Props = $props();

	const isGeo = $derived(matcher === 'geosite' || matcher === 'geoip');
</script>

<div class="rule-left">
	<button
		class="rule-text"
		class:inline-name={matcher === 'domain' || nested}
		onclick={onEdit}
		aria-label={t('rules.edit', { name: rule.name })}
	>
		<span class="rule-name" title={formatRuleDisplayName(rule.name)}>
			{matcher === 'final'
				? t('rules.everythingElse') || 'Всё остальное'
				: formatRuleDisplayName(rule.name)}
		</span>
		{#if !nested || isGeo}<span class="rule-details">
				{matcher === 'final'
					? t('rules.finalDetails') || 'MATCH'
					: isGeo
						? matcher === 'geosite'
							? 'GeoSite'
							: 'GeoIP'
						: matcher === 'domain'
							? subscriptionName
							: serverName}
			</span>{/if}
	</button>
</div>

<style>
	.rule-left {
		display: flex;
		align-items: center;
		gap: 6px;
		min-width: 0;
		flex: 1;
	}
	.rule-text {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 2px;
		min-width: 0;
		width: 100%;
		background: none;
		border: 0;
		padding: 0;
		text-align: left;
		justify-content: center;
		line-height: 14px;
	}
	.rule-text.inline-name {
		flex-direction: row;
		flex-wrap: wrap;
		justify-content: flex-start;
		align-items: baseline;
		gap: 6px;
	}
	.rule-name {
		font-size: 14px;
		line-height: 20px;
		font-weight: 400;
		letter-spacing: -0.28px;
		max-width: 100%;
		overflow-wrap: anywhere;
		white-space: normal;
	}
	.rule-details {
		font-size: 10px;
		line-height: 14px;
		overflow-wrap: anywhere;
		white-space: normal;
		letter-spacing: 0;
		color: #ffffff80;
	}
</style>
