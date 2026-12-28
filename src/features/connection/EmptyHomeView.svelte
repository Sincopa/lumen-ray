<script lang="ts">
	import ErrorNotice from '../../components/ErrorNotice.svelte';
	import { tick } from 'svelte';
	import pasteIcon from '../../assets/icons/copy.svg';
	import { catalog } from '../../lib/services';
	import { errorCode } from '../../lib/services/errors';
	import { t } from '../../lib/i18n';
	import {
		buildSubscriptionSource,
		parseSubscriptionInput,
	} from '../../lib/utils/subscriptionSource';

	let editing = $state(false);
	let source = $state('');
	let prefix = $state('');
	let explicitPrefix = $state(false);
	let busy = $state(false);
	let error = $state('');
	let input = $state<HTMLInputElement | null>(null);

	function applySource(raw: string, resetPrefix = false) {
		const parsed = parseSubscriptionInput(
			raw,
			resetPrefix ? '' : prefix,
			resetPrefix ? false : explicitPrefix,
			'',
		);
		prefix = parsed.prefix;
		source = parsed.value;
		explicitPrefix = parsed.explicitPrefix;
		error = '';
	}

	async function open() {
		editing = true;
		error = '';
		await tick();
		input?.focus();
	}

	async function paste() {
		if (busy) return;
		try {
			const text = (await navigator.clipboard.readText()).trim();
			if (text) applySource(text, true);
		} catch {
			// Leave manual entry available when clipboard access is denied.
		}
		input?.focus();
	}

	function close() {
		if (busy) return;
		editing = false;
		source = '';
		prefix = '';
		explicitPrefix = false;
		error = '';
	}

	async function submit() {
		if (busy) return;
		const cleanSource = buildSubscriptionSource(source, prefix, explicitPrefix);
		if (!cleanSource) return;
		busy = true;
		error = '';
		try {
			await catalog.importSubscription(cleanSource);
		} catch (cause) {
			error = t('errors.' + errorCode(cause));
			input?.focus();
		} finally {
			busy = false;
		}
	}

	function handleKeydown(event: KeyboardEvent) {
		if (event.key === 'Enter') {
			event.preventDefault();
			void submit();
		} else if (event.key === 'Escape') {
			event.preventDefault();
			close();
		} else if (event.key === 'Backspace' && !source && prefix) {
			prefix = '';
			explicitPrefix = false;
		}
	}
</script>

<div class="empty-home-view">
	<div
		class="profile-control"
		class:editing
		class:busy
		class:filled={!!source.trim() || !!prefix}
	>
		<button
			class="add-profile-btn"
			class:hidden={editing}
			onclick={open}
			type="button"
			aria-hidden={editing}
			aria-label={t('subscriptions.addProfile')}
			tabindex={editing ? -1 : 0}
		>
			<span class="paste-glyph" aria-hidden="true">
				<img src={pasteIcon} alt="" width="34" height="34" />
			</span>
			<span class="btn-label">{t('subscriptions.addLink')}</span>
		</button>

		<div class="source-editor" aria-hidden={!editing}>
			<button
				class="paste-btn"
				type="button"
				onclick={paste}
				disabled={busy}
				tabindex={editing ? 0 : -1}
				aria-label={t('subscriptions.pasteLink')}
			>
				<img src={pasteIcon} alt="" width="34" height="34" />
			</button>
			<div class="input-wrap">
				{#if prefix}<span class="input-prefix">{prefix}</span>{/if}
				<input
					bind:this={input}
					bind:value={source}
					oninput={() => applySource(source)}
					onkeydown={handleKeydown}
					type="text"
					inputmode="url"
					autocomplete="off"
					spellcheck="false"
					disabled={busy}
					tabindex={editing ? 0 : -1}
					aria-label={t('subscriptions.domainLink')}
					placeholder={prefix ? '' : t('subscriptions.addLink')}
				/>
			</div>
			<button
				class="submit-link"
				type="button"
				onclick={submit}
				disabled={busy || !source.trim()}
				aria-label={t('subscriptions.importLink')}
			>
				<span aria-hidden="true">→</span>
			</button>
		</div>
	</div>

	{#if error}
		<ErrorNotice text={error} onDismiss={() => (error = '')} />
	{/if}
</div>

<style>
	.empty-home-view {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		width: 100%;
		height: 100%;
		flex: 1;
		min-height: 0;
		transform: translateY(-41.5px);
		user-select: none;
	}

	.profile-control {
		position: relative;
		width: min(100%, 300px);
		height: 63px;
		border-radius: 24px;
		background: var(--design-panel);
		box-shadow: var(--design-edge);
		-webkit-backdrop-filter: blur(16px);
		backdrop-filter: blur(16px);
		overflow: hidden;
		transition:
			width 360ms var(--ease-spring),
			background-color 220ms ease,
			box-shadow 220ms ease;
	}

	.profile-control:not(.editing) {
		width: min(100%, 231px);
	}

	.profile-control.editing {
		width: min(100%, 236px);
		background: #ffffff05;
		box-shadow: var(--design-edge);
	}
	.profile-control.editing.filled {
		width: min(100%, 300px);
	}

	.add-profile-btn,
	.source-editor {
		position: absolute;
		inset: 0;
		width: 100%;
		height: 100%;
	}

	.add-profile-btn {
		display: flex;
		align-items: center;
		gap: 14px;
		padding: 0 20px 0 7px;
		border: 0;
		background: transparent;
		color: #fff;
		transition:
			opacity 160ms ease,
			transform 240ms var(--ease-spring);
	}

	.add-profile-btn.hidden {
		opacity: 0;
		transform: scale(0.88);
		pointer-events: none;
	}

	.profile-control:not(.editing):hover {
		background: rgba(255, 255, 255, 0.05);
	}

	.profile-control:not(.editing):active {
		transform: scale(0.97);
	}

	.paste-glyph {
		display: grid;
		place-items: center;
		flex: 0 0 50px;
		width: 50px;
		height: 50px;
		border-radius: 16px;
		background: linear-gradient(#ffffff1a, #99999900), #ffffff0d;
	}
	.paste-glyph img {
		display: block;
	}

	.btn-label {
		font-size: 18px;
		font-weight: 400;
		color: rgba(255, 255, 255, 0.5);
		letter-spacing: -0.72px;
		white-space: nowrap;
	}

	.source-editor {
		display: flex;
		align-items: center;
		gap: 14px;
		padding: 0 7px;
		opacity: 0;
		transform: scale(1.08);
		pointer-events: none;
		transition:
			opacity 180ms ease 60ms,
			transform 320ms var(--ease-spring);
	}

	.editing .source-editor {
		opacity: 1;
		transform: scale(1);
		pointer-events: auto;
	}

	.paste-btn {
		display: grid;
		place-items: center;
		width: 50px;
		height: 50px;
		flex: 0 0 50px;
		padding: 0;
		border: 0;
		border-radius: 16px;
		background: linear-gradient(#ffffff1a, #99999900), #ffffff0d;
		transition:
			background-color 160ms ease,
			transform 180ms var(--ease-spring);
	}

	.paste-btn img {
		display: block;
	}

	.paste-btn:hover:not(:disabled) {
		background: linear-gradient(#ffffff1a, #99999900), #ffffff1a;
	}

	.paste-btn:active:not(:disabled) {
		transform: scale(0.94);
	}

	.paste-btn:disabled {
		opacity: 1;
	}

	.busy .paste-btn img {
		animation: importing 900ms ease-in-out infinite alternate;
	}

	.input-wrap {
		display: flex;
		align-items: center;
		gap: 2px;
		flex: 1;
		min-width: 0;
		height: 100%;
	}

	.input-prefix {
		flex-shrink: 0;
		color: rgba(255, 255, 255, 0.4);
		font-family: var(--font-family-base);
		font-size: 18px;
		letter-spacing: -0.04em;
		user-select: none;
	}

	.source-editor input {
		flex: 1;
		min-width: 0;
		width: 100%;
		height: 100%;
		padding: 0 !important;
		border: 0 !important;
		border-radius: 0 !important;
		outline: 0 !important;
		background: transparent !important;
		box-shadow: none !important;
		color: rgba(255, 255, 255, 0.9);
		font-family: var(--font-family-base);
		font-size: 18px;
		letter-spacing: -0.04em;
		user-select: text;
	}

	.source-editor input::placeholder {
		color: rgba(255, 255, 255, 0.5);
		opacity: 1;
	}

	.submit-link {
		width: 36px;
		height: 36px;
		min-width: 36px;
		padding: 0;
		border: 0;
		border-radius: 50%;
		background: #fff;
		color: #111;
		font-size: 20px;
		line-height: 1;
		transition:
			opacity 160ms ease,
			transform 180ms var(--ease-spring);
	}

	.submit-link:hover:not(:disabled) {
		transform: scale(1.06);
	}

	.submit-link:disabled {
		opacity: 0;
		pointer-events: none;
	}

	.profile-control:not(.filled) .submit-link {
		display: none;
	}

	@keyframes importing {
		to {
			transform: scale(0.72);
			opacity: 0.5;
		}
	}

	@media (prefers-reduced-motion: reduce) {
		.profile-control,
		.add-profile-btn,
		.source-editor,
		.paste-btn img {
			animation: none;
			transition-duration: 0ms;
		}
	}
</style>
