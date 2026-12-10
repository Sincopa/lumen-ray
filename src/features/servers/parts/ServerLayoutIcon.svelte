<script lang="ts">
	let { grid }: { grid: boolean } = $props();
</script>

<!-- Figma Section 5, 270:14409 and 270:14410. Each cell retargets from its
     current geometry, so reversing a toggle never restarts the morph. -->
<span class="layout-icon btn-icon" class:grid aria-hidden="true">
	<span class="shape a"></span>
	<span class="shape b"></span>
	<span class="shape c"></span>
	<span class="shape d"></span>
</span>

<style>
	.layout-icon {
		position: relative;
		display: block;
		width: 28px;
		height: 28px;
		opacity: var(--icon-rest, 0.5);
		transition: opacity var(--hover-duration) var(--ease-hover);
	}
	.shape {
		position: absolute;
		inset: 0;
		background: #fff;
		transition:
			clip-path 240ms var(--ease-smooth),
			opacity 160ms ease;
	}
	.a {
		clip-path: inset(8.1667px 7px 17.5px 7px round 1.1667px);
	}
	.b {
		clip-path: inset(12.8333px 7px 12.8333px 7px round 1.1667px);
	}
	.c,
	.d {
		clip-path: inset(17.5px 7px 8.1667px 7px round 1.1667px);
	}
	.d {
		opacity: 0;
	}
	/* Exact Section 5 rectangles, scaled from the source 24px to the header's 28px. */
	.layout-icon:not(.grid) .a {
		clip-path: inset(7px 15.1667px 15.1667px 7px round 1.4433px);
	}
	.layout-icon:not(.grid) .b {
		clip-path: inset(15.1667px 15.1667px 7px 7px round 1.4433px);
	}
	.layout-icon:not(.grid) .c {
		clip-path: inset(7px 7px 15.1667px 15.1667px round 1.4433px);
	}
	.layout-icon:not(.grid) .d {
		clip-path: inset(15.1667px 7px 7px 15.1667px round 1.4433px);
		opacity: 1;
	}
	@media (hover: hover) and (pointer: fine) {
		:global(button:hover) > .layout-icon {
			opacity: 1;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.shape {
			transition: opacity 120ms ease;
		}
	}
</style>
