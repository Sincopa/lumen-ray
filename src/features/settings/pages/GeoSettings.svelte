<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '../../../lib/i18n';
	import { geoUpdate } from '../../../lib/services/geoDatabase';
	import ActionCard from '../ui/ActionCard.svelte';
	import SettingHint from '../ui/SettingHint.svelte';

	const geoState = geoUpdate.state;

	onMount(() => void geoUpdate.loadInfo());

	function label(): string {
		switch ($geoState.status) {
			case 'checking':
				return t('settings.checkingUpdates');
			case 'downloading':
				return t('settings.downloadingUpdate');
			case 'available':
				return t('settings.downloadUpdate', {
					version: $geoState.latestVersion ?? '',
				});
			case 'latest':
				return t('settings.latestVersionInstalled');
			case 'error':
				return t('common.retry');
			default:
				return $geoState.info && !$geoState.info.valid
					? t('settings.updateDatabases')
					: t('settings.checkUpdates');
		}
	}

	function handleAction() {
		if (
			$geoState.status === 'available' ||
			($geoState.info && !$geoState.info.valid)
		) {
			void geoUpdate.install();
		} else {
			void geoUpdate.check();
		}
	}

	function hintText(): string | undefined {
		if ($geoState.error) {
			return t('errors.' + $geoState.error) || t('settings.geoDataCorrupted');
		}
		if ($geoState.info) {
			const date = $geoState.info.updatedAt
				? ' · ' + new Date($geoState.info.updatedAt).toLocaleDateString()
				: '';
			return `${$geoState.info.source}${date}`;
		}
		return undefined;
	}
</script>

<ActionCard
	label={t('settings.currentVersion')}
	value={$geoState.info?.version || '—'}
	action={label()}
	onclick={handleAction}
	disabled={['checking', 'downloading'].includes($geoState.status)}
	success={$geoState.status === 'latest'}
	primary={$geoState.status === 'available'}
	progress={$geoState.status === 'downloading'
		? ($geoState.progress ?? 0)
		: null}
	error={Boolean($geoState.error || ($geoState.info && !$geoState.info.valid))}
/>
<SettingHint text={hintText()} alert={Boolean($geoState.error)} />
