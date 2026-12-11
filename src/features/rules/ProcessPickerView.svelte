<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import { runtime } from '../../lib/runtime';
	import { getProcesses, getRuleIcons } from '../../lib/services/processes';
	import { isAndroid } from '../../lib/platform';
	import { catalog } from '../../lib/services';
	import { createDeferredTask } from '../../lib/utils/deferredTask';
	import backIcon from '../../assets/icons/back.svg';
	import yandexIcon from '../../assets/yandex.png';
	import searchIcon from '../../assets/icons/search.svg';
	import checkIcon from '../../assets/icons/check-dark.svg';
	import crossIcon from '../../assets/icons/close.svg';
	import IconButton from '../../components/IconButton.svelte';
	import fileIcon from '../../assets/icons/file.svg';
	import RoundCheckbox from '../../components/RoundCheckbox.svelte';
	import { t } from '../../lib/i18n';
	import { tooltip } from '../../lib/actions/tooltip';

	const searchTask = createDeferredTask();
	onDestroy(searchTask.cancel);

	interface Props {
		selectedProcess?: string | string[];
		/** `path` picks executables by full path (the kill switch), not by name. */
		selectBy?: 'name' | 'path';
		/** Programs that cannot be picked are left out of the list. */
		hide?: (process: ProcessItem) => boolean;
		onSelect: (processNames: string[]) => void;
		onCancel: () => void;
	}

	let {
		selectedProcess = 'youtube.com/',
		selectBy = 'name',
		hide,
		onSelect,
		onCancel,
	}: Props = $props();

	interface ProcessItem {
		id: string;
		name: string;
		detail: string;
		icon?: string;
	}

	let processes = $state<ProcessItem[]>(
		runtime.isTauri
			? []
			: [
					{
						id: 'discord',
						name: 'Discord',
						detail: '%LOCALAPPDATA%\\Discord',
					},
					{
						id: 'yandex',
						name: 'Yandex',
						detail: '%LOCALAPPDATA%\\Yandex',
						icon: yandexIcon,
					},
					{
						id: 'youtube',
						name: 'youtube.com/',
						detail: 'youtube.com',
					},
					{
						id: 'chrome',
						name: 'chrome.exe',
						detail: 'C:\\Program Files\\Google\\Chrome\\Application',
					},
					{
						id: 'telegram',
						name: 'Telegram.exe',
						detail: 'C:\\Users\\user\\AppData\\Roaming\\Telegram Desktop',
					},
					{
						id: 'steam',
						name: 'steam.exe',
						detail: 'C:\\Program Files (x86)\\Steam',
					},
					{
						id: 'spotify',
						name: 'Spotify.exe',
						detail: 'C:\\Users\\user\\AppData\\Roaming\\Spotify',
					},
				],
	);
	onMount(() => {
		let disposed = false;
		// Android lists apps without icons first, then fills them in batches.
		async function loadIcons(items: ProcessItem[]) {
			for (let start = 0; start < items.length; start += 48) {
				const names = items.slice(start, start + 48).map((item) => item.name);
				const icons = await getRuleIcons(names).catch(
					() => ({}) as Record<string, string>,
				);
				if (disposed) return;
				processes = processes.map((item) =>
					icons[item.name] ? { ...item, icon: icons[item.name] } : item,
				);
			}
		}
		if (runtime.isTauri)
			void getProcesses()
				.then((items) => {
					if (disposed) return;
					processes = items;
					if (isAndroid) void loadIcons(items);
				})
				.catch(() => catalog.persistenceError.set(true));
		return () => {
			disposed = true;
		};
	});

	function parseInitial(sel?: string | string[]): string[] {
		if (Array.isArray(sel)) return [...sel];
		if (typeof sel === 'string' && sel.trim()) {
			return sel
				.split(',')
				.map((s) => s.trim())
				.filter(Boolean);
		}
		return [];
	}

	// svelte-ignore state_referenced_locally
	let selected = $state<string[]>(parseInitial(selectedProcess));
	let searchMode = $state<boolean>(false);
	let searchQuery = $state<string>('');
	let searchInputEl = $state<HTMLInputElement | null>(null);

	const normalizedQuery = $derived(searchQuery.toLowerCase());
	const selectedNames = $derived(new Set(selected));
	// A macOS app is saved as its bundle folder so its helper processes match too.
	function processKey(process: ProcessItem) {
		if (selectBy === 'path') return process.detail;
		return process.id.endsWith('.app/') ? process.id : process.name;
	}
	let filteredProcesses = $derived(
		processes.filter(
			(p) =>
				!hide?.(p) &&
				(p.name.toLowerCase().includes(normalizedQuery) ||
					p.detail.toLowerCase().includes(normalizedQuery)),
		),
	);

	// "Select all" covers the rows the search shows.
	const allShownSelected = $derived(
		filteredProcesses.length > 0 &&
			filteredProcesses.every((p) => selectedNames.has(processKey(p))),
	);
	function toggleSelectAll() {
		const shown = new Set(filteredProcesses.map(processKey));
		selected = allShownSelected
			? selected.filter((name) => !shown.has(name))
			: [...selected, ...[...shown].filter((name) => !selectedNames.has(name))];
	}

	function toggleSelect(name: string) {
		if (selectedNames.has(name)) {
			selected = selected.filter((n) => n !== name);
		} else {
			selected = [...selected, name];
		}
	}

	let searchClosing = $state<boolean>(false);

	function handleOpenSearch() {
		searchMode = true;
		searchClosing = false;
		searchTask.schedule(() => searchInputEl?.focus(), 180);
	}

	function handleCloseSearch() {
		searchClosing = true;
		searchTask.schedule(() => {
			searchMode = false;
			searchClosing = false;
			searchQuery = '';
		}, 280);
	}

	function handleConfirm() {
		if (selected.length > 0) {
			onSelect(selected);
		} else {
			onCancel();
		}
	}

	function handleKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			e.preventDefault();
			if (searchMode) {
				handleCloseSearch();
			} else {
				onCancel();
			}
		} else if (e.key === 'Enter' && !searchMode) {
			e.preventDefault();
			handleConfirm();
		}
	}
</script>

<svelte:window onkeydown={handleKeydown} />

<section
	class="process-picker-view"
	aria-label={t('rules.selectProcess') || 'Выбор процесса'}
>
	<!-- Blocking every running program is never what a path list is for. -->
	{#if filteredProcesses.length > 1 && selectBy === 'name'}
		<div class="select-all-row">
			<button
				type="button"
				class="select-all-btn"
				aria-pressed={allShownSelected}
				onclick={toggleSelectAll}
			>
				<span>{t('rules.selectAll')}</span>
				<RoundCheckbox asSpan checked={allShownSelected} />
			</button>
		</div>
	{/if}

	<!-- Processes List -->
	<div class="process-list" role="list">
		{#if isAndroid}
			<p class="android-hint">{t('settings.appsHint')}</p>
		{/if}
		{#each filteredProcesses as item (item.id)}
			{@const isChecked = selectedNames.has(processKey(item))}
			<button
				type="button"
				class="process-row"
				class:selected-row={isChecked}
				onclick={() => toggleSelect(processKey(item))}
			>
				<div class="process-left">
					<div class="app-icon-box">
						{#if item.icon}
							<img src={item.icon} alt="" class="app-icon-img" />
						{:else}
							<span class="generic-file-icon">
								<img src={fileIcon} alt="" width="24" height="24" />
							</span>
						{/if}
					</div>
					<div class="process-info">
						<!-- Android: the app label is the title, the package the detail. -->
						<span
							class="process-name"
							use:tooltip={isAndroid ? item.detail : item.name}
						>
							{isAndroid ? item.detail : item.name}
						</span>
						<span
							class="process-detail"
							use:tooltip={isAndroid ? item.name : item.detail}
						>
							{isAndroid ? item.name : item.detail}
						</span>
					</div>
				</div>

				<div class="process-right">
					<div class="round-indicator" class:checked={isChecked}></div>
				</div>
			</button>
		{:else}
			<p class="empty-msg">{t('rules.empty') || 'Процессы не найдены'}</p>
		{/each}
	</div>

	<!-- Bottom Navigation / Search Bar -->
	<div class="bottom-container">
		<div class="bottom-wrapper">
			<!-- Screen 15: Standard 3-button bottom bar -->
			<div class="standard-bar" class:bar-hidden={searchMode}>
				<IconButton
					design
					icon={backIcon}
					ariaLabel={t('common.back')}
					size="lg"
					variant="surface"
					onclick={onCancel}
				/>
				<IconButton
					design
					icon={searchIcon}
					ariaLabel={t('common.search')}
					size="lg"
					variant="surface"
					onclick={handleOpenSearch}
				/>
				<IconButton
					design
					icon={checkIcon}
					ariaLabel={t('common.save')}
					size="lg"
					variant="primary"
					disabled={selected.length === 0}
					onclick={handleConfirm}
				/>
			</div>

			<!-- Screen 16: Expanded Search bar pill from center outward -->
			<div
				class="search-pill"
				class:search-open={searchMode && !searchClosing}
				class:search-closing={searchClosing}
			>
				<img src={searchIcon} alt="" class="search-pill-icon" />
				<input
					bind:this={searchInputEl}
					type="text"
					class="search-pill-input"
					placeholder={t('rules.searchPlaceholder') || 'Поиск процесса...'}
					bind:value={searchQuery}
					autocomplete="off"
					spellcheck="false"
				/>
				<button
					type="button"
					class="close-search-btn"
					onclick={handleCloseSearch}
					aria-label={t('common.close')}
				>
					<img src={crossIcon} alt="" class="close-icon" />
				</button>
			</div>
		</div>
	</div>
</section>

<style>
	.process-picker-view {
		display: flex;
		flex-direction: column;
		width: 100%;
		height: 100%;
		flex: 1;
		min-height: 0;
		justify-content: space-between;
		box-sizing: border-box;
		padding-top: 0;
		position: relative;
	}

	/* Figma: a 28px row at y=72, its knob 20px from the right, 16px above the list. */
	.select-all-row {
		display: flex;
		justify-content: flex-end;
		flex-shrink: 0;
		height: 28px;
		margin-bottom: 16px;
		padding-right: 16px;
	}
	.select-all-btn {
		display: flex;
		align-items: center;
		gap: 16px;
		padding: 0;
		border: 0;
		background: transparent;
		color: #fff;
		font-family: 'Satoshi', var(--font-family-base);
		font-size: 12px;
		font-weight: 500;
		line-height: 16.2px;
	}

	.process-list {
		display: flex;
		flex-direction: column;
		gap: 6px;
		width: 100%;
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		padding-bottom: 96px;
		scrollbar-width: none;
	}

	.process-list::-webkit-scrollbar {
		display: none;
	}

	.process-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		min-height: 56px;
		flex-shrink: 0;
		padding: 12px;
		border-radius: 32px;
		background: transparent !important;
		border: none !important;
		outline: none !important;
		box-shadow: none !important;
		cursor: pointer;
		box-sizing: border-box;
		width: 100%;
		transition: background-color 150ms ease;
		font: inherit;
		color: inherit;
		text-align: left;
	}

	.process-row:hover,
	.process-row:focus-visible {
		background: var(--design-panel) !important;
		outline: none !important;
	}

	.process-left {
		flex: 1;
		display: flex;
		align-items: center;
		gap: 6px;
		min-width: 0;
	}

	.app-icon-box {
		width: 32px;
		height: 32px;
		min-width: 32px;
		border-radius: 50%;
		display: flex;
		align-items: center;
		justify-content: center;
		background: #efefef;
		overflow: hidden;
	}

	.app-icon-img {
		width: 100%;
		height: 100%;
		object-fit: contain;
		image-rendering: auto;
		transform: translateZ(0);
	}

	.generic-file-icon {
		display: flex;
		align-items: center;
		justify-content: center;
		color: #00000080;
	}

	.process-info {
		display: flex;
		flex-direction: column;
		gap: 1px;
		min-width: 0;
	}

	.process-name {
		font-size: 14px;
		font-weight: 400;
		line-height: 18.2px;
		letter-spacing: -0.28px;
		color: #ffffff;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.process-detail {
		font-size: 12px;
		line-height: 15.6px;
		color: #ffffff80;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.process-right {
		flex-shrink: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		padding-left: 8px;
	}

	/* Glass well with a white knob when selected. */
	.round-indicator {
		display: grid;
		place-items: center;
		width: 28px;
		height: 28px;
		border-radius: 50%;
		background: #ffffff0a;
		-webkit-backdrop-filter: blur(25px);
		backdrop-filter: blur(25px);
		flex-shrink: 0;
	}
	.round-indicator::after {
		content: '';
		width: 24px;
		height: 24px;
		border-radius: 50%;
		background: #fff;
		box-shadow: 0 2px 7.7px #00000040;
		/* Grows out of the well rather than out of nothing. */
		opacity: 0;
		transform: scale(0.4);
		transition:
			opacity 120ms var(--ease-out),
			transform 180ms var(--ease-spring);
	}
	.round-indicator.checked::after {
		opacity: 1;
		transform: scale(1);
	}

	.android-hint {
		color: rgba(255, 255, 255, 0.5);
		font-size: 12px;
		line-height: 1.4;
		margin: 4px 4px 12px;
	}

	.empty-msg {
		color: rgba(255, 255, 255, 0.5);
		font-size: 14px;
		text-align: center;
		margin-top: 24px;
	}

	.bottom-container {
		position: absolute;
		left: calc(var(--nav-inset) - 16px);
		right: calc(var(--nav-inset-end) - 16px);
		bottom: var(--nav-bottom);
		z-index: 20;
		display: flex;
		align-items: center;
		height: var(--nav-height);
	}

	.bottom-wrapper {
		position: relative;
		width: 100%;
		height: 50px;
		display: flex;
		align-items: center;
		justify-content: center;
	}

	.standard-bar {
		width: 100%;
		height: 50px;
		display: flex;
		justify-content: space-between;
		align-items: center;
		padding: 0;
		box-sizing: border-box;
		transition:
			opacity 200ms ease,
			transform 200ms ease;
		opacity: 1;
		transform: scale(1);
	}

	.standard-bar.bar-hidden {
		opacity: 0;
		transform: scale(0.92);
		pointer-events: none;
	}

	/* Search bar pill (Screen 16): animates width from center outward (50px -> 100%) and back */
	.search-pill {
		position: absolute;
		top: 0;
		left: 50%;
		transform: translateX(-50%);
		width: 50px;
		height: 50px;
		border-radius: 124px;
		background: rgba(0, 0, 0, 0.45);
		border: 1px solid transparent;
		-webkit-backdrop-filter: blur(16px);
		backdrop-filter: blur(16px);
		display: flex;
		align-items: center;
		padding: 0 8px 0 11px;
		box-sizing: border-box;
		gap: 5px;
		opacity: 0;
		pointer-events: none;
		overflow: hidden;
		white-space: nowrap;
		transition:
			width 280ms cubic-bezier(0.2, 0.9, 0.3, 1),
			opacity 180ms ease,
			border-color 180ms ease;
	}

	.search-pill:focus-within {
		border-color: rgba(255, 255, 255, 0.35);
	}

	.search-pill.search-open {
		width: 100%;
		opacity: 1;
		pointer-events: auto;
	}

	.search-pill.search-closing {
		width: 50px;
		opacity: 0;
		pointer-events: none;
		transition:
			width 280ms cubic-bezier(0.2, 0.9, 0.3, 1),
			opacity 200ms ease 60ms;
	}

	/* Full 28px box: the glyph has built-in padding, like the other design icons. */
	.search-pill-icon {
		width: 28px;
		height: 28px;
		object-fit: contain;
		filter: brightness(0) invert(1);
		opacity: 0.8;
		flex-shrink: 0;
	}

	.search-pill-input {
		flex: 1;
		min-width: 0;
		height: 100%;
		background: transparent !important;
		border: none !important;
		outline: none !important;
		box-shadow: none !important;
		border-radius: 0 !important;
		color: #ffffff;
		font-size: 14px;
		font-family: inherit;
		padding: 0 !important;
		-webkit-appearance: none;
		appearance: none;
		opacity: 0;
		transition: opacity 140ms ease;
	}

	.search-pill.search-open .search-pill-input {
		opacity: 1;
		transition: opacity 180ms ease 90ms;
	}

	.search-pill.search-closing .search-pill-input {
		opacity: 0;
		transition: opacity 80ms ease;
	}

	.close-search-btn {
		width: 36px;
		height: 36px;
		border-radius: 50%;
		background: var(--design-light);
		border: none;
		cursor: pointer;
		display: flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
		opacity: 0;
		box-shadow: var(--design-light-rim);
		transition:
			transform 160ms var(--ease-spring),
			opacity 140ms ease;
	}

	.search-pill.search-open .close-search-btn {
		opacity: 1;
		transition:
			transform 160ms var(--ease-spring),
			opacity 180ms ease 90ms;
	}

	.search-pill.search-closing .close-search-btn {
		opacity: 0;
		transition: opacity 80ms ease;
	}

	.close-search-btn:hover {
		transform: scale(1.06);
	}

	.close-search-btn:active {
		transform: scale(0.94);
	}

	.close-icon {
		width: 14px;
		height: 14px;
		object-fit: contain;
		filter: brightness(0);
	}
</style>
