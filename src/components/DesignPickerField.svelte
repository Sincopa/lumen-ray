<script lang="ts">
	import type { Snippet } from 'svelte';
	import chevronIcon from '../assets/icons/chevron-right.svg';

	interface Props {
		/** "Выбрать сервер": the prompt while empty, a small caption once chosen. */
		label: string;
		chosen: boolean;
		/** 32px round flag or badge in front of a chosen value. */
		media?: Snippet;
		/** The chosen value, shown under the caption. */
		children?: Snippet;
		/** sm: a 12px value (process count), md: a 14px value next to the media. */
		size?: 'sm' | 'md';
		ariaLabel?: string;
		onclick: () => void;
	}

	let {
		label,
		chosen,
		media,
		children,
		size = 'sm',
		ariaLabel,
		onclick,
	}: Props = $props();

	const withMedia = $derived(chosen && !!media);
</script>

<!-- Figma Component 58 selector: the prompt shrinks into a caption above the
     chosen value, 300 ms ease-out like the prototype's Smart Animate. -->
<button
	type="button"
	class="picker-field {size}"
	class:chosen
	class:with-media={withMedia}
	aria-label={ariaLabel}
	{onclick}
>
	{#if media}
		<span class="picker-media" aria-hidden={!withMedia}>{@render media()}</span>
	{/if}
	<span class="picker-label">{label}</span>
	<span class="picker-value" aria-hidden={!chosen}>
		{#if chosen}{@render children?.()}{/if}
	</span>
	<img src={chevronIcon} alt="" class="picker-chevron" />
</button>

<style>
	.picker-field {
		position: relative;
		display: flex;
		flex-direction: column;
		justify-content: center;
		flex-shrink: 0;
		width: 100%;
		min-height: 60px;
		padding: 10.8px 54px 10.8px 24px;
		gap: 2px;
		border: 0;
		border-radius: 24px;
		background: var(--design-panel);
		color: #fff;
		backdrop-filter: blur(25px);
		text-align: left;
		box-sizing: border-box;
		transition: background-color var(--field-duration) var(--ease-field);
	}
	.picker-field.chosen {
		background: var(--design-panel-open);
		gap: 2px;
	}
	@media (hover: hover) and (pointer: fine) {
		.picker-field:hover {
			background: #ffffff14;
		}
	}
	.picker-label,
	.picker-value {
		min-width: 0;
		width: 100%;
		overflow-wrap: anywhere;
		white-space: normal;
	}
	.picker-label {
		font-size: 14px;
		line-height: 18.2px;
		letter-spacing: -0.28px;
		transform: translateY(10.1px);
		transform-origin: left center;
		transition:
			transform var(--field-duration) var(--ease-field),
			color var(--field-duration) var(--ease-field);
	}
	.chosen .picker-label {
		transform: scale(0.8571);
		color: #ffffff40;
	}
	.picker-value {
		display: flex;
		min-height: 18.2px;
		opacity: 0;
		transition: opacity var(--field-duration) var(--ease-field);
		align-items: center;
		gap: 6px;
	}
	.chosen .picker-value {
		opacity: 1;
	}
	.sm .picker-value {
		font-size: 12px;
		line-height: 15.6px;
		letter-spacing: -0.24px;
	}
	.md .picker-value {
		font-size: 14px;
		line-height: 18.2px;
	}
	.with-media {
		padding-left: 56px;
	}
	.picker-media {
		position: absolute;
		top: 14px;
		left: 14px;
		display: grid;
		place-items: center;
		width: 32px;
		height: 32px;
		opacity: 0;
		transition: opacity var(--field-duration) var(--ease-field);
	}
	.with-media .picker-media {
		opacity: 1;
	}
	.picker-chevron {
		position: absolute;
		top: calc(50% - 12px);
		right: 18px;
		width: 24px;
		height: 24px;
	}
</style>
