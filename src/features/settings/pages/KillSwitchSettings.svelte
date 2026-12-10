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
		emergencyUnlockKillSwitch,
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
	let countriesDraft = $derived($killSwitch.blockedCountries.join(', '));

	let guard = $derived($killSwitch.guard);
	let guardStatusText = $derived.by(() => {
		if (!guard || guard.state === 'off') return '';
		if (guard.state === 'allowed') {
			return guard.country
				? t('settings.killSwitchStatusAllowed', { country: guard.country })
				: t('settings.killSwitchStatusAllowedNoGeo');
		}
		if (guard.state === 'checking') {
			return t('settings.killSwitchStatusChecking');
		}
		return t('settings.killSwitchStatusBlocked', {
			frozen: String(guard.frozenCount),
			locked: String(guard.lockedCount),
		});
	});
	let canEmergencyUnlock = $derived(
		$killSwitch.enabled ||
			leftover ||
			(guard?.frozenCount ?? 0) > 0 ||
			(guard?.lockedCount ?? 0) > 0,
	);

	onMount(() => {
		void refreshKillSwitchStatus();
		const timer = setInterval(() => void refreshKillSwitchStatus(), 3000);
		return () => clearInterval(timer);
	});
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

	function saveCountries() {
		const parsed = countriesDraft
			.split(/[\s,;]+/)
			.map((c) => c.trim().toUpperCase())
			.filter((c) => /^[A-Z]{2}$/.test(c));
		const unique = [...new Set(parsed)];
		countriesDraft = unique.join(', ');
		if (unique.join(',') !== $killSwitch.blockedCountries.join(',')) {
			void saveKillSwitch($killSwitch.enabled, paths, {
				blockedCountries: unique,
			});
		}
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
	{#if guardStatusText}
		<div
			class="ks-status"
			class:ks-status-allowed={guard?.state === 'allowed'}
			class:ks-status-checking={guard?.state === 'checking'}
			class:ks-status-blocked={guard?.state === 'blocked'}
		>
			<span class="ks-dot"></span>
			<span>{guardStatusText}</span>
		</div>
	{/if}
	<SettingHint text={t('settings.killSwitchHint')} />
</section>

<section class="settings-section">
	<h2 class="section-title">{t('settings.killSwitchProtection')}</h2>
	<div class="settings-group">
		<SettingRow label={t('settings.killSwitchFreeze')}>
			<ToggleSwitch
				mode="checkbox"
				disabled={locked}
				ariaLabel={t('settings.killSwitchFreeze')}
				checked={$killSwitch.freezeProcesses}
				onchange={(value) =>
					void saveKillSwitch($killSwitch.enabled, paths, {
						freezeProcesses: value,
					})}
			/>
		</SettingRow>
		<SettingRow label={t('settings.killSwitchLockLaunch')}>
			<ToggleSwitch
				mode="checkbox"
				disabled={locked}
				ariaLabel={t('settings.killSwitchLockLaunch')}
				checked={$killSwitch.blockLaunch}
				onchange={(value) =>
					void saveKillSwitch($killSwitch.enabled, paths, {
						blockLaunch: value,
					})}
			/>
		</SettingRow>
		<SettingRow label={t('settings.killSwitchGeoCheck')}>
			<ToggleSwitch
				mode="checkbox"
				disabled={locked}
				ariaLabel={t('settings.killSwitchGeoCheck')}
				checked={$killSwitch.geoCheck}
				onchange={(value) =>
					void saveKillSwitch($killSwitch.enabled, paths, {
						geoCheck: value,
					})}
			/>
		</SettingRow>
		{#if $killSwitch.geoCheck}
			<div class="ks-countries">
				<label class="ks-countries-label" for="ks-countries-input">
					{t('settings.killSwitchBlockedCountries')}
				</label>
				<input
					id="ks-countries-input"
					class="ks-countries-input"
					type="text"
					disabled={locked}
					placeholder={t('settings.killSwitchBlockedCountriesPlaceholder')}
					bind:value={countriesDraft}
					onblur={saveCountries}
					onkeydown={(event) => {
						if (event.key === 'Enter') {
							event.currentTarget.blur();
						}
					}}
				/>
			</div>
		{/if}
	</div>
	<SettingHint text={t('settings.killSwitchProtectionHint')} />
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
{#if canEmergencyUnlock && !$killSwitchBusy}
	<section class="settings-section">
		<div class="settings-group">
			<SettingRow
				label={t('settings.killSwitchEmergencyUnlock')}
				showChevron
				onclick={() => void emergencyUnlockKillSwitch()}
			/>
		</div>
		<SettingHint text={t('settings.killSwitchEmergencyUnlockHint')} />
	</section>
{/if}
{#if $nativeSettings.networkMode === 'proxy'}
	<SettingHint text={t('settings.killSwitchProxyHint')} />
{/if}
<SettingHint text={t('settings.killSwitchAdmin')} />

<style>
	.ks-status {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 10px 14px;
		margin-top: 8px;
		border-radius: 12px;
		font-family: var(--font-family-base);
		font-size: 13px;
		color: rgba(255, 255, 255, 0.85);
		background: rgba(255, 255, 255, 0.06);
	}
	.ks-dot {
		width: 8px;
		height: 8px;
		border-radius: 50%;
		flex: 0 0 8px;
		background: rgba(255, 255, 255, 0.4);
	}
	.ks-status-allowed .ks-dot {
		background: #4ade80;
	}
	.ks-status-checking .ks-dot {
		background: #fbbf24;
	}
	.ks-status-blocked .ks-dot {
		background: #f87171;
	}
	.ks-countries {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		min-height: 48px;
		padding: 8px 0;
	}
	.ks-countries-label {
		font-family: var(--font-family-base);
		font-size: 14px;
		color: #fff;
		letter-spacing: -0.02em;
	}
	.ks-countries-input {
		width: 150px;
		padding: 6px 10px;
		border-radius: 8px;
		border: 1px solid rgba(255, 255, 255, 0.12);
		background: rgba(255, 255, 255, 0.05);
		color: #fff;
		font-family: var(--font-family-base);
		font-size: 13px;
		text-align: right;
		text-transform: uppercase;
		outline: none;
	}
	.ks-countries-input:focus {
		border-color: rgba(255, 255, 255, 0.35);
	}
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
