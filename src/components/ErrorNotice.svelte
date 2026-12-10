<script lang="ts">
	import { fade } from 'svelte/transition';
	import { rise } from '../lib/motion';
	import { ERROR_NOTICE_MS } from '../lib/services/connection';
	import { t } from '../lib/i18n';
	import RollingNumber from './RollingNumber.svelte';
	import infoIcon from '../assets/icons/error-info.svg';
	import closeIcon from '../assets/icons/close.svg';

	let {
		text,
		expiresAt,
		onDismiss,
	}: {
		text: string;
		expiresAt?: number | null;
		onDismiss: () => void;
	} = $props();
	const parts = $derived.by(() => {
		const match = /^(.+?[.:!?])\s+(.+)$/s.exec(text);
		return match
			? { title: match[1].replace(/:$/, '.'), detail: match[2] }
			: { title: text, detail: '' };
	});
	let seconds = $state(ERROR_NOTICE_MS / 1000);
	$effect(() => {
		void text;
		const deadline = expiresAt ?? Date.now() + ERROR_NOTICE_MS;
		const dismiss = onDismiss;
		let dismissed = false;
		const update = () => {
			const remaining = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
			seconds = remaining;
			if (!remaining && !dismissed) {
				dismissed = true;
				dismiss();
			}
		};
		update();
		const timer = setInterval(update, 250);
		return () => clearInterval(timer);
	});
</script>

<div
	class="error-position"
	in:rise={{ y: 8, duration: 220 }}
	out:fade={{ duration: 140 }}
>
	<div class="error-notice" class:detailed={!!parts.detail} role="alert">
		<img
			class="error-icon"
			src={infoIcon}
			alt=""
			width={parts.detail ? 24 : 16}
			height={parts.detail ? 24 : 16}
		/>
		<div class="error-copy">
			<span class="error-title">{parts.title}</span>
			{#if parts.detail}<span class="error-detail">{parts.detail}</span>{/if}
		</div>
		<div class="error-controls">
			<span class="error-countdown" aria-hidden="true">
				<RollingNumber value={seconds} />{t('home.secondsShort')}
			</span>
			<button
				type="button"
				class="error-close"
				aria-label={t('common.close')}
				onclick={onDismiss}
			>
				<img src={closeIcon} alt="" width="18" height="18" />
			</button>
		</div>
	</div>
</div>

<style>
	.error-position {
		position: absolute;
		inset: auto 16px 206px;
		z-index: 45;
		display: flex;
		justify-content: center;
		pointer-events: none;
	}
	.error-notice {
		display: flex;
		align-items: center;
		gap: 10px;
		max-width: 100%;
		min-height: 40px;
		padding: 10px 12px 10px 16px;
		border-radius: 24px;
		background: linear-gradient(#ff4b5a33, #ff4b5a33), #00000080;
		backdrop-filter: blur(25px);
		color: #fff;
		pointer-events: auto;
	}
	.error-notice.detailed {
		align-items: flex-start;
		gap: 8px;
		width: 100%;
		padding: 16px 12px;
	}
	.error-icon {
		flex-shrink: 0;
		display: block;
	}
	.detailed .error-icon {
		margin-top: 2px;
	}
	.error-copy {
		display: flex;
		flex-direction: column;
		gap: 8px;
		min-width: 0;
		flex: 1;
	}
	.error-title {
		font-size: 14px;
		line-height: 18px;
		letter-spacing: -0.28px;
		overflow-wrap: anywhere;
	}
	.detailed .error-title {
		font-weight: 500;
	}
	.error-detail {
		color: #ffffffbf;
		font-size: 12px;
		line-height: 1.3;
		overflow-wrap: anywhere;
		user-select: text;
	}
	.error-controls {
		display: flex;
		align-items: center;
		gap: 6px;
		flex-shrink: 0;
		height: 22px;
		padding: 2px 2px 2px 8px;
		border-radius: 123px;
		background: #ffffff0d;
	}
	.error-countdown {
		display: inline-flex;
		color: #ffffffbf;
		font-size: 12px;
		line-height: 1.2;
		letter-spacing: -0.24px;
		font-variant-numeric: tabular-nums;
	}
	.error-close {
		display: grid;
		place-items: center;
		width: 18px;
		height: 18px;
		min-height: 0;
		padding: 0;
		border: 0;
		border-radius: 50%;
		background: #ffffff26;
		transition:
			background-color 160ms ease,
			transform 160ms var(--ease-spring);
	}
	.error-close img {
		display: block;
	}
	.error-close:active {
		transform: scale(0.9);
	}
	@media (hover: hover) and (pointer: fine) {
		.error-close:hover {
			background: #ffffff40;
		}
	}
	@media (max-height: 430px) {
		.error-position {
			bottom: 160px;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.error-close {
			transition: background-color 120ms ease;
		}
		.error-close:active {
			transform: none;
		}
	}
</style>
