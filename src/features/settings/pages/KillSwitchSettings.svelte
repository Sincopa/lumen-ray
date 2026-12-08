<script lang="ts">
	import { onMount } from 'svelte';
	import SettingRow from '../../../components/SettingRow.svelte';
	import ToggleSwitch from '../../../components/ToggleSwitch.svelte';
	import SettingHint from '../ui/SettingHint.svelte';
	import fileIcon from '../../../assets/icons/file.svg';
	import closeIcon from '../../../assets/icons/close.svg';
	import plusIcon from '../../../assets/icons/plus.svg';
	import { runtime } from '../../../lib/runtime';
	import { t } from '../../../lib/i18n';
	import { nativeSettings } from '../../../lib/services/settings';
	import {
		dismissKillSwitchSuggestion,
		killSwitch,
		killSwitchBusy,
		killSwitchError,
		refreshKillSwitchStatus,
		saveKillSwitch,
	} from '../../../lib/services/killSwitch';

	interface Props {
		/** Opens the list of running programs. */
		onAdd: () => void;
	}
	let { onAdd }: Props = $props();

	let paths = $derived($killSwitch.apps.map((app) => app.path));
	let locked = $derived(!runtime.isTauri || $killSwitchBusy);
	// The filters for a non-empty list should be in Windows; say so when not.
	let inactive = $derived(
		$killSwitch.enabled &&
			$killSwitch.active === false &&
			$killSwitch.apps.some((app) => !app.missing),
	);
	// Filters with nothing on to keep them: settings that were lost or not saved.
	let leftover = $derived(
		(!$killSwitch.enabled || $killSwitch.apps.length === 0) &&
			$killSwitch.active === true,
	);

	onMount(() => void refreshKillSwitchStatus());
	let errorText = $derived(
		$killSwitchError === 'permissionDenied'
			? t('settings.killSwitchDenied')
			: $killSwitchError
				? t('errors.' + $killSwitchError)
				: '',
	);

	function remove(path: string) {
		void saveKillSwitch(
			$killSwitch.enabled,
			paths.filter((known) => known !== path),
		);
	}

	// Programs listed ones started; only shown while the switch is on.
	let suggestions = $derived(
		$killSwitch.enabled ? $killSwitch.suggestions : [],
	);
</script>

<section class="settings-section">
	<div class="settings-group">
		<SettingRow label={t('settings.killSwitchToggle')}>
			<ToggleSwitch
				mode="checkbox"
				disabled={locked}
				ariaLabel={t('settings.killSwitchToggle')}
				checked={$killSwitch.enabled}
				onchange={(value) => void saveKillSwitch(value, paths)}
			/>
		</SettingRow>
	</div>
	<SettingHint text={t('settings.killSwitchHint')} />
</section>

<section class="settings-section">
	<h2 class="section-title">{t('settings.killSwitchApps')}</h2>
	<div class="settings-group">
		{#each $killSwitch.apps as app (app.path)}
			<div class="ks-app">
				<!-- The same icon box as the program picker. -->
				<span class="ks-icon">
					{#if app.icon}
						<img src={app.icon} alt="" class="ks-icon-img" />
					{:else}
						<img src={fileIcon} alt="" width="24" height="24" />
					{/if}
				</span>
				<span class="ks-text">
					<span class="ks-name">
						{app.name}
						{#if app.origin}
							<span class="ks-origin">
								{t('settings.killSwitchPartOf', { name: app.origin })}
							</span>
						{/if}
					</span>
					<span
						class="ks-path"
						class:ks-missing={app.missing || app.unprotected}
						title={app.path}
					>
						{app.missing
							? t('settings.killSwitchMissing')
							: app.unprotected
								? t('settings.killSwitchUnprotected')
								: app.path}
					</span>
				</span>
				<button
					type="button"
					class="ks-remove"
					aria-label={t('settings.killSwitchRemove', { name: app.name })}
					disabled={locked}
					onclick={() => remove(app.path)}
				>
					<img src={closeIcon} alt="" width="16" height="16" />
				</button>
			</div>
		{/each}
		<SettingRow
			label={t('settings.killSwitchAdd')}
			showChevron
			onclick={$killSwitchBusy ? undefined : onAdd}
		/>
	</div>
	{#if $killSwitch.apps.length === 0}
		<SettingHint text={t('settings.killSwitchEmpty')} />
	{:else}
		<SettingHint text={t('settings.killSwitchVersions')} />
	{/if}
</section>

{#if suggestions.length > 0}
	<section class="settings-section">
		<h2 class="section-title">{t('settings.killSwitchSuggested')}</h2>
		<div class="settings-group">
			{#each suggestions as suggestion (suggestion.path)}
				<div class="ks-app">
					<span class="ks-icon">
						{#if suggestion.icon}
							<img src={suggestion.icon} alt="" class="ks-icon-img" />
						{:else}
							<img src={fileIcon} alt="" width="24" height="24" />
						{/if}
					</span>
					<span class="ks-text">
						<span class="ks-name">{suggestion.name}</span>
						<span class="ks-path" title={suggestion.path}>
							{t('settings.killSwitchStartedBy', { name: suggestion.origin })}
						</span>
					</span>
					<button
						type="button"
						class="ks-remove"
						aria-label={t('settings.killSwitchSuggestionAdd', {
							name: suggestion.name,
						})}
						disabled={locked}
						onclick={() =>
							void saveKillSwitch($killSwitch.enabled, [
								...paths,
								suggestion.path,
							])}
					>
						<img src={plusIcon} alt="" width="16" height="16" />
					</button>
					<button
						type="button"
						class="ks-remove"
						aria-label={t('settings.killSwitchSuggestionDismiss', {
							name: suggestion.name,
						})}
						disabled={locked}
						onclick={() => void dismissKillSwitchSuggestion(suggestion.path)}
					>
						<img src={closeIcon} alt="" width="16" height="16" />
					</button>
				</div>
			{/each}
		</div>
		<SettingHint text={t('settings.killSwitchSuggestedHint')} />
	</section>
{/if}

<SettingHint text={errorText} alert />
{#if inactive && !$killSwitchBusy}
	<SettingHint text={t('settings.killSwitchInactive')} alert />
	<div class="settings-group">
		<SettingRow
			label={t('settings.killSwitchReapply')}
			showChevron
			onclick={() => void saveKillSwitch(true, paths)}
		/>
	</div>
{:else if $killSwitch.pending && !$killSwitchBusy}
	<SettingHint text={t('settings.killSwitchPending')} alert />
	<div class="settings-group">
		<SettingRow
			label={t('settings.killSwitchReapply')}
			showChevron
			onclick={() => void saveKillSwitch(true, paths)}
		/>
	</div>
{:else if leftover && !$killSwitchBusy}
	<SettingHint text={t('settings.killSwitchLeftover')} alert />
	<div class="settings-group">
		<!-- Saving the state as it is removes filters it does not need. -->
		<SettingRow
			label={t('settings.killSwitchClear')}
			showChevron
			onclick={() => void saveKillSwitch($killSwitch.enabled, paths)}
		/>
	</div>
{/if}
{#if $nativeSettings.networkMode === 'proxy'}
	<SettingHint text={t('settings.killSwitchProxyHint')} />
{/if}
<SettingHint text={t('settings.killSwitchAdmin')} />

<style>
	.ks-app {
		display: flex;
		align-items: center;
		gap: 12px;
		min-height: 56px;
		padding: 8px 0;
		box-sizing: border-box;
	}
	.ks-icon {
		display: grid;
		place-items: center;
		flex: 0 0 32px;
		height: 32px;
		border-radius: 50%;
		background: #efefef;
		overflow: hidden;
	}
	.ks-icon-img {
		width: 100%;
		height: 100%;
		object-fit: contain;
	}
	.ks-text {
		display: flex;
		flex-direction: column;
		gap: 2px;
		flex: 1;
		min-width: 0;
	}
	.ks-name,
	.ks-path {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-family: var(--font-family-base);
		letter-spacing: -0.02em;
	}
	.ks-name {
		font-size: 14px;
		color: #fff;
	}
	.ks-path {
		font-size: 12px;
		color: rgba(255, 255, 255, 0.45);
	}
	.ks-origin {
		margin-left: 6px;
		font-size: 12px;
		color: rgba(255, 255, 255, 0.45);
	}
	.ks-path.ks-missing {
		white-space: normal;
		color: #feb2b2;
	}
	.ks-remove {
		display: grid;
		place-items: center;
		flex: 0 0 32px;
		height: 32px;
		padding: 0;
		border: 0;
		border-radius: 50%;
		background: rgba(255, 255, 255, 0.05);
		cursor: pointer;
		transition: background-color 0.15s ease;
	}
	.ks-remove:disabled {
		cursor: not-allowed;
		opacity: 0.5;
	}
	@media (hover: hover) and (pointer: fine) {
		.ks-remove:not(:disabled):hover {
			background: rgba(255, 255, 255, 0.12);
		}
	}
</style>
