<script lang="ts">
	import type { Rule, RuleMatcher } from '../../../lib/services/catalog';
	import { t } from '../../../lib/i18n';
	import { tooltip } from '../../../lib/actions/tooltip';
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
	const displayName = $derived(
		matcher === 'final'
			? t('rules.everythingElse') || 'Всё остальное'
			: formatRuleDisplayName(rule.name),
	);
	const details = $derived(
		matcher === 'final'
			? t('rules.finalDetails') || 'MATCH'
			: isGeo
				? matcher === 'geosite'
					? 'GeoSite'
					: 'GeoIP'
				: matcher === 'domain'
					? subscriptionName
					: serverName,
	);
</script>

<div class="rule-left">
	<button
		class="rule-text"
		class:inline-name={matcher === 'domain' || nested}
		onclick={onEdit}
		aria-label={t('rules.edit', { name: rule.name })}
	>
		<span class="rule-name" use:tooltip={displayName}>
			{displayName}
		</span>
		{#if !nested || isGeo}<span
				class="rule-details"
				use:tooltip={details ?? ''}
			>
				{details}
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
		justify-content: flex-start;
		align-items: baseline;
		gap: 6px;
	}
	.rule-name,
	.rule-details {
		min-width: 0;
		max-width: 100%;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	.rule-name {
		font-size: 14px;
		line-height: 20px;
		font-weight: 400;
		letter-spacing: -0.28px;
	}
	.rule-details {
		font-size: 10px;
		line-height: 14px;
		letter-spacing: 0;
		color: #ffffff80;
	}
</style>
