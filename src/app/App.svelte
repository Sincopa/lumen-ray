<script lang="ts">
	import { screen, screenOut } from '../lib/motion';
	import ErrorNotice from '../components/ErrorNotice.svelte';
	import BackgroundShader from './chrome/BackgroundShader.svelte';
	import WindowHeader from './chrome/WindowHeader.svelte';
	import BottomNav from './chrome/BottomNav.svelte';
	import TabHeader from './chrome/TabHeader.svelte';
	import ConnectionView from '../features/connection/ConnectionView.svelte';
	import EmptyHomeView from '../features/connection/EmptyHomeView.svelte';
	import BrightnessView from '../features/connection/BrightnessView.svelte';
	import SubscriptionsView from '../features/subscriptions/SubscriptionsView.svelte';
	import ServersView from '../features/servers/ServersView.svelte';
	import SettingsView from '../features/settings/SettingsView.svelte';
	import RulesView from '../features/rules/RulesView.svelte';
	import AddProfileView from '../features/subscriptions/AddProfileView.svelte';
	import { catalog, connection } from '../lib/services';
	import { t } from '../lib/i18n';
	import { runtime } from '../lib/runtime';
	import { applicationUpdate } from '../lib/services/applicationUpdate';
	import { shell } from './shell.svelte';
	import { tabHeader } from './tabHeader.svelte';
	import { installLifecycle } from './lifecycle.svelte';

	installLifecycle();

	const connectionStore = connection.state;
	const catalogStore = catalog.state;
	const persistenceError = catalog.persistenceError;
	const applicationUpdateState = applicationUpdate.state;

	let connectionState = $derived($connectionStore.status);
	let backdropTone = $state<'light' | 'dark'>('dark');
	let info = $derived($connectionStore.info);
	let hasSubscriptions = $derived($catalogStore.subscriptions.length > 0);
	let routingMode = $derived($catalogStore.routingMode);
	// A pending connection shows the server it is heading to, not the last one.
	let shownServerId = $derived(
		$connectionStore.target ?? info?.serverId ?? $catalogStore.selectedServerId,
	);
	let selectedServer = $derived(
		$catalogStore.servers.find((s) => s.id === shownServerId),
	);
	let selectedCountry = $derived(selectedServer?.countryCode ?? 'fi');
	let selectedSubscription = $derived(
		$catalogStore.subscriptions.find(
			(s) => s.id === selectedServer?.subscriptionId,
		),
	);
	// Servers and rules share one header that stays put between them. It
	// follows the tab on screen: a leaving view still holds the header until it
	// is destroyed, and the header must not linger over the next tab.
	let showTabHeader = $derived(
		!shell.importing &&
			(shell.currentTab === 'servers' ||
				(shell.currentTab === 'rules' && shell.ruleChrome === 'default')) &&
			!!tabHeader.slots &&
			!tabHeader.slots.hidden,
	);
	let tabHeaderHeight = $state(60);
	// Screens slide toward where the new tab sits in the bar.
	let tabDir = $derived(shell.direction(shell.currentTab, shell.prevTab));
	// The header slides in with a tab that brings it, and only fades back on
	// the tab that hid it (rules selection, a rule sub-screen).
	const header = { slide: 20, hiddenOn: '', shown: false };
	$effect.pre(() => {
		const shown = showTabHeader;
		const tab = shell.currentTab;
		if (shown && !header.shown) header.slide = header.hiddenOn === tab ? 0 : 20;
		if (!shown && header.shown) header.hiddenOn = tab;
		header.shown = shown;
	});

	let subscriptionExpired = $derived(
		selectedSubscription?.status === 'expired' ||
			(typeof selectedSubscription?.daysRemaining === 'number' &&
				selectedSubscription.daysRemaining <= 0),
	);
	const shownError = $derived.by(() => {
		if (shell.actionError) {
			const text = shell.actionError;
			return {
				text,
				dismiss: () => {
					if (shell.actionError === text) shell.actionError = '';
				},
			};
		}
		if ($persistenceError)
			return {
				text: t('errors.storage'),
				dismiss: () => catalog.persistenceError.set(false),
			};
		if ($connectionStore.error) {
			const code = $connectionStore.error;
			const expiresAt = $connectionStore.errorExpiresAt;
			return {
				text: t('errors.' + code),
				expiresAt,
				dismiss: () => {
					if (
						$connectionStore.error === code &&
						$connectionStore.errorExpiresAt === expiresAt
					)
						connection.dismissError();
				},
			};
		}
		return null;
	});
</script>

<main class="app-viewport">
	<!-- Native WebGL2 Background Fluid Light Shader -->
	<BackgroundShader
		active={connectionState === 'connected'}
		suspended={!shell.brightnessOpen &&
			(shell.currentTab !== 'home' || shell.importing || !hasSubscriptions)}
		onBackdropTone={(tone) => (backdropTone = tone)}
	/>

	{#if shell.brightnessOpen}
		<BrightnessView
			lightBackdrop={backdropTone === 'light'}
			onClose={() => {
				// Brightness is opened from settings, so leaving it goes back there.
				shell.brightnessOpen = false;
				shell.goToTab('settings');
			}}
		/>
	{/if}

	<div
		class="app-ui design-screen"
		class:brightness-hidden={shell.brightnessOpen}
		class:settings-open={shell.currentTab === 'settings'}
		class:dim-backdrop={shell.currentTab !== 'home' ||
			!hasSubscriptions ||
			shell.importing}
	>
		<!-- Top Desktop Window Bar -->
		<WindowHeader
			title="Lumen"
			showQuickActions={shell.currentTab !== 'settings' || shell.importing}
			darkSurface={shell.currentTab !== 'home' ||
				!hasSubscriptions ||
				shell.importing}
			lightBackdrop={backdropTone === 'light'}
			isSettingsOpen={shell.currentTab === 'settings'}
			onOpenSettings={() => {
				shell.brightnessOpen = false;
				if (shell.importing) {
					shell.importing = false;
					shell.pendingImport = '';
					shell.goToTab('settings');
					return;
				}
				shell.goToTab(shell.currentTab === 'settings' ? 'home' : 'settings');
			}}
		/>

		<p class="demo-notice sr-only">{runtime.isTauri ? '' : t('demo.notice')}</p>

		<!-- The views stack in one fixed box: a tab change never moves the box,
		     so the leaving screen stays exactly where it was (the face does not
		     jump) while the next one slides in over it. -->
		<div
			class="view-content"
			style:--tab-header-space={showTabHeader
				? `${tabHeaderHeight}px`
				: undefined}
		>
			<!-- The tab header floats over the top of the views; views that use
			     it start below it (--tab-header-space). -->
			{#if showTabHeader}
				<div
					class="tab-header-host"
					bind:clientHeight={tabHeaderHeight}
					in:screen|global={{ dir: tabDir, distance: header.slide }}
					out:screenOut|global={{ dir: tabDir, distance: 0 }}
				>
					<TabHeader />
				</div>
			{/if}

			{#if shell.importing}
				<div
					class="tab-view"
					in:screen={{ dir: 1 }}
					out:screenOut={{ dir: -1 }}
				>
					<AddProfileView
						initialSource={shell.pendingImport}
						onClose={() => {
							shell.importing = false;
							shell.pendingImport = '';
						}}
						onSuccess={() => {
							shell.importing = false;
							shell.pendingImport = '';
							shell.goToTab('home');
						}}
					/>
				</div>
			{:else}
				{#key shell.currentTab}
					<div
						class="tab-view"
						in:screen|global={{ dir: tabDir }}
						out:screenOut|global={{ dir: tabDir, distance: 0 }}
					>
						{#if shell.currentTab === 'home'}
							{#if !hasSubscriptions}
								<EmptyHomeView />
							{:else}
								<ConnectionView
									{connectionState}
									{info}
									{selectedCountry}
									server={selectedServer}
									busy={$connectionStore.busy}
									error={$connectionStore.error}
									onRetry={() => connection.initialize()}
									onToggle={shell.toggleConnection}
									onSelectServer={() => shell.goToTab('servers')}
									updateVersion={$applicationUpdateState.version}
									updating={$applicationUpdateState.status === 'downloading'}
									updateProgress={$applicationUpdateState.progress}
									onInstallUpdate={() => void applicationUpdate.install()}
									{subscriptionExpired}
								/>
							{/if}
						{:else if shell.currentTab === 'subscriptions'}
							<SubscriptionsView />
						{:else if shell.currentTab === 'servers'}
							<ServersView
								selectedId={shownServerId ?? ''}
								disabled={connectionState === 'initializing'}
								onSelect={shell.chooseServer}
								onManageSubscription={() => shell.goToTab('subscriptions')}
							/>
						{:else if shell.currentTab === 'settings'}
							<SettingsView
								onClose={() =>
									shell.goToTab(
										shell.prevTab === 'settings' ? 'home' : shell.prevTab,
									)}
								onOpenBrightness={() => {
									shell.brightnessOpen = true;
									shell.goToTab('home');
								}}
							/>
						{:else if shell.currentTab === 'rules'}
							<RulesView
								onChromeChange={(mode) => (shell.ruleChrome = mode)}
								onSelectionChange={(bar) => (shell.selectionBar = bar)}
								onPresetsChange={(open) => (shell.presetsAction = open)}
							/>
						{/if}
					</div>
				{/key}
			{/if}
			{#if shownError}
				<ErrorNotice
					text={shownError.text}
					expiresAt={shownError.expiresAt}
					onDismiss={shownError.dismiss}
				/>
			{/if}
		</div>

		<!-- Bottom Navigation Bar -->
		{#if !shell.importing && shell.currentTab !== 'settings' && (shell.currentTab !== 'rules' || shell.ruleChrome !== 'picker')}
			<BottomNav
				currentTab={shell.currentTab}
				{routingMode}
				{hasSubscriptions}
				showAdd={shell.currentTab === 'subscriptions' ||
					(shell.currentTab === 'home' && subscriptionExpired)}
				onTabChange={shell.goToTab}
				onModeChange={shell.changeMode}
				selection={shell.currentTab === 'rules' &&
				shell.ruleChrome === 'selection'
					? shell.selectionBar
					: null}
				onPresets={shell.currentTab === 'rules' &&
				shell.ruleChrome === 'default'
					? shell.presetsAction
					: null}
				onActionClick={() => (shell.importing = true)}
			/>
		{/if}
	</div>
</main>

<style>
	.demo-notice {
		font-size: 12px;
		color: #d6c4ed;
		margin: 0 0 8px;
		text-align: center;
	}
	.app-viewport {
		position: relative;
		width: min(var(--app-width), 100vw);
		height: min(var(--app-height), 100dvh);
		display: flex;
		justify-content: center;
		align-items: center;
		overflow: hidden;
		background-color: #08080b;
		border-radius: var(--radius-window) var(--radius-window)
			var(--radius-window-bottom) var(--radius-window-bottom);
		/* Scales the entire UI (text, spacing, icons) proportionally.
		   --app-width/height stay at their base values; the native window is resized
		   separately to accommodate the zoomed content. macOS zooms the WebView
		   natively instead and keeps this at 1 (see applyScale). */
		zoom: var(--ui-css-zoom, 1);
	}

	.app-ui {
		position: relative;
		z-index: 10;
		display: flex;
		flex-direction: column;
		width: 100%;
		max-width: var(--app-width);
		min-width: 0;
		height: 100%;
		min-height: 0;
		padding: 16px 16px 0;
		box-sizing: border-box;
		border-radius: var(--radius-window) var(--radius-window)
			var(--radius-window-bottom) var(--radius-window-bottom);
		transition: background-color 0.3s ease;
	}
	/* Compact decorative metrics keep their cap geometry. Item names retain
	   full line boxes so multiple lines and descenders have enough room. */
	.design-screen :global(:is(.logo, .metric-label, .metric-val, .updated-time)),
	.design-screen :global(.action-pill > span) {
		text-box-trim: trim-both;
		text-box-edge: cap alphabetic;
	}

	.app-ui::before {
		content: '';
		position: absolute;
		inset: 0;
		background-color: rgba(54, 54, 54, 0.85);
		/* background-image: linear-gradient(
      to top,
      rgba(0, 0, 0, 0.25) 0px,
      rgba(0, 0, 0, 0) 260px
    ); */
		backdrop-filter: blur(12px);
		background-repeat: no-repeat;
		background-position: bottom;
		border-radius: var(--radius-window) var(--radius-window)
			var(--radius-window-bottom) var(--radius-window-bottom);
		pointer-events: none;
		z-index: -1;
		opacity: 0;
		transition: opacity 0.35s var(--ease-soft);
	}

	.app-ui.dim-backdrop::before {
		opacity: 1;
	}
	/* Figma: #020202 under a 2% white veil. */
	.app-ui.design-screen::before {
		background: #070707;
		backdrop-filter: none;
	}
	/* Opaque window header; the settings scroller continues the gradient below it. */
	.app-ui.settings-open::after {
		content: '';
		position: absolute;
		inset: 0 0 auto;
		height: 72px;
		z-index: 15;
		pointer-events: none;
		background: #070707;
	}
	.app-ui.settings-open > :global(.window-header) {
		z-index: 30;
	}

	/* The brightness screen keeps the window header; everything else hides. */
	.app-ui.brightness-hidden {
		z-index: 40;
		pointer-events: none;
	}
	.app-ui.brightness-hidden > :global(:not(.window-header)) {
		visibility: hidden;
	}
	.app-ui.brightness-hidden > :global(.window-header) {
		pointer-events: auto;
	}

	.view-content {
		display: flex;
		flex-direction: column;
		flex: 1;
		width: 100%;
		overflow: hidden;
		position: relative;
		min-height: 0;
	}

	.tab-header-host {
		position: absolute;
		top: 0;
		left: 0;
		right: 0;
		z-index: 20;
	}

	.tab-view {
		display: flex;
		flex-direction: column;
		flex: 1;
		width: 100%;
		overflow: hidden;
		position: absolute;
		inset: 0;
	}
</style>
