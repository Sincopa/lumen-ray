<script lang="ts">
	import { onMount } from 'svelte';
	import { shaderSettings } from '../../lib/stores/shaderSettings.svelte';
	import { createBackgroundRenderer } from './shader/renderer';

	let {
		active = false,
		suspended = false,
		onBackdropTone,
	}: {
		active?: boolean;
		suspended?: boolean;
		onBackdropTone?: (tone: 'light' | 'dark') => void;
	} = $props();
	let canvas: HTMLCanvasElement;
	let renderer = $state<ReturnType<typeof createBackgroundRenderer> | null>(
		null,
	);
	$effect(() => {
		void shaderSettings.enabled;
		void shaderSettings.exposure;
		void shaderSettings.idleColorA;
		void shaderSettings.idleColorB;
		void shaderSettings.colorA;
		void shaderSettings.colorB;
		renderer?.update(active, suspended);
	});
	onMount(() => {
		renderer = createBackgroundRenderer(canvas, (tone) =>
			onBackdropTone?.(tone),
		);
		return () => renderer?.destroy();
	});
</script>

<canvas
	bind:this={canvas}
	class="shader-canvas"
	class:disabled={!shaderSettings.enabled}
	aria-hidden="true"
></canvas>

<style>
	.shader-canvas.disabled {
		visibility: hidden;
	}
	.shader-canvas {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
		pointer-events: none;
		z-index: 0;
		background: #08080b;
		display: block;
		filter: blur(4px);
		transform: scale(1.025);
	}
	:global(:root[data-platform='android']) .shader-canvas {
		filter: none;
		transform: none;
	}
</style>
