<script lang="ts">
	import RollingNumber from '../../../components/RollingNumber.svelte';
	import StatusDot from '../../../components/StatusDot.svelte';
	import { t } from '../../../lib/i18n';
	import type { Server } from '../../../lib/services/catalog';
	import spinnerIcon from '../../../assets/icons/spinner.svg';

	let {
		latency,
		pinging,
		selected,
		grid = false,
	}: {
		latency: Server['latency'];
		pinging: boolean;
		selected: boolean;
		grid?: boolean;
	} = $props();

	let readingWidth = $state(0);
	let measured = $state(false);
	let spinning = $state(false);
	$effect(() => {
		if (pinging) {
			spinning = true;
			return;
		}
		if (!spinning) return;
		const timer = setTimeout(() => (spinning = false), 180);
		return () => clearTimeout(timer);
	});

	/**
	 * Track the rendered width so the status dot follows the reading in either layout.
	 * @param node - Wrapper shared by the latency value and loading indicator.
	 * @returns A cleanup hook that disconnects the observer on unmount.
	 */
	function measure(node: HTMLElement) {
		const observer = new ResizeObserver(([entry]) => {
			readingWidth = entry.contentRect.width;
			measured = true;
		});
		observer.observe(node);
		return { destroy: () => observer.disconnect() };
	}
</script>

<span class="ping" class:grid class:selected class:pinging aria-busy={pinging}>
	<span class="ping-reading" use:measure>
		<span
			class="ping-value"
			class:muted={latency === 'timeout'}
			aria-hidden={pinging}
		>
			{#if typeof latency === 'number'}
				<RollingNumber value={latency} />
				<span>ms</span>
			{:else if latency === 'timeout'}
				{t('servers.timeout')}
			{:else}
				—
			{/if}
		</span>
		<span class="ping-loading" aria-hidden={!pinging}>
			<img
				class="ping-spinner"
				class:spinning
				src={spinnerIcon}
				alt={t('servers.pinging')}
				width="16"
				height="16"
			/>
		</span>
	</span>
	{#if selected}
		<span
			class="ping-dot"
			class:measured
			style:transform="translateX({grid
				? readingWidth + 6
				: -readingWidth - 6}px)"
		>
			<StatusDot size={8} />
		</span>
	{/if}
</span>

<style>
	.ping {
		position: relative;
		display: inline-flex;
		flex-shrink: 0;
		align-items: center;
		font-size: 14px;
		font-weight: 500;
		line-height: 18px;
		letter-spacing: 0.28px;
		white-space: nowrap;
		color: #fff;
	}
	.ping.selected {
		padding-left: 14px;
	}
	.ping-reading {
		position: relative;
		display: inline-grid;
		align-items: center;
		min-width: 42px;
		min-height: 24px;
	}
	.ping-value {
		display: inline-flex;
		align-items: center;
		justify-content: flex-end;
		gap: 5px;
		opacity: 1;
		transition: opacity 180ms var(--ease-out);
	}
	.ping-value.muted {
		font-weight: 400;
		color: #ffffff80;
	}
	.ping-loading {
		position: absolute;
		inset: 0;
		display: flex;
		align-items: center;
		justify-content: flex-end;
		opacity: 0;
		transition: opacity 180ms var(--ease-out);
	}
	.pinging .ping-value {
		opacity: 0;
	}
	.pinging .ping-loading {
		opacity: 1;
	}
	.ping-spinner {
		display: block;
		margin: 4px;
	}
	.ping-spinner.spinning {
		animation: ping-spin 900ms linear infinite;
	}
	.ping-dot {
		position: absolute;
		right: 0;
		display: flex;
		opacity: 0;
	}
	.ping-dot.measured {
		transition:
			transform 180ms var(--ease-out),
			opacity 180ms var(--ease-out);
	}
	.selected .ping-dot.measured {
		opacity: 1;
	}
	.grid {
		align-self: end;
		justify-self: start;
		color: #ffffffbf;
		margin-bottom: -4px;
	}
	.grid.selected {
		padding-left: 0;
		padding-right: 14px;
		color: #fff;
	}
	.grid .ping-reading {
		min-width: 0;
		min-height: 18px;
	}
	.grid .ping-value,
	.grid .ping-loading {
		justify-content: flex-start;
	}
	.grid .ping-spinner {
		margin: 0;
	}
	.grid .ping-dot {
		left: 0;
		right: auto;
	}
	@keyframes ping-spin {
		to {
			transform: rotate(360deg);
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.ping-value,
		.ping-loading,
		.ping-dot.measured {
			transition: none;
		}
		.ping-spinner {
			animation: none;
		}
	}
</style>
