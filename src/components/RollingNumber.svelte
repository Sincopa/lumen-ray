<script lang="ts">
	let { value, minDigits = 1 }: { value: number; minDigits?: number } =
		$props();

	let text = $derived(
		String(Math.max(0, Math.round(value))).padStart(minDigits, '0'),
	);
</script>

<span class="rolling-number">
	<span class="ghost">{text}</span>
	<span class="columns" aria-hidden="true">
		{#each text as digit, index (text.length - index)}
			<span class="column">
				<span
					class="strip"
					style:transform="translateY({-Number(digit) * 10}%)"
				>
					{#each { length: 10 }, n}
						<span>{n}</span>
					{/each}
				</span>
			</span>
		{/each}
	</span>
</span>

<style>
	.rolling-number {
		position: relative;
		display: inline-block;
		line-height: 1;
		font-variant-numeric: tabular-nums;
		white-space: nowrap;
	}

	.ghost {
		color: transparent;
	}

	.columns {
		position: absolute;
		inset: 0;
		display: flex;
	}

	.column {
		flex: 1;
		height: 100%;
		overflow: hidden;
	}

	.strip {
		display: flex;
		flex-direction: column;
		height: 1000%;
		transition: transform 0.5s var(--ease-spring);
	}

	.strip > span {
		flex: 0 0 10%;
		height: 10%;
		display: flex;
		align-items: center;
		justify-content: center;
		text-align: center;
	}

	@media (prefers-reduced-motion: reduce) {
		.strip {
			transition: none;
		}
	}
</style>
