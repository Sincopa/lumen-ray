import { shaderSettings } from '../stores/shaderSettings.svelte';
import { isAndroid } from '../platform';

const SHOW_DELAY = 300;
const WARM_WINDOW = 300;
let lastVisibleAt = 0;

function isWarm() {
	return performance.now() - lastVisibleAt < WARM_WINDOW;
}

/**
 * Attach a desktop tooltip for hover and keyboard focus.
 * @param node - Anchor used to position the tooltip.
 * @param text - Plain text, including the full label when the anchor truncates it.
 * @returns Svelte action hooks for text updates and cleanup. Both are inert on Android.
 */
export function tooltip(node: HTMLElement, text: string) {
	if (isAndroid) return { update() {}, destroy() {} };
	let tip: HTMLDivElement | null = null;
	let raf = 0;
	let timer = 0;

	function schedule() {
		if (tip || timer) return;
		if (isWarm()) {
			create(true);
			return;
		}
		timer = window.setTimeout(() => {
			timer = 0;
			create();
		}, SHOW_DELAY);
	}

	function handleFocus() {
		if (node.matches(':focus-visible')) create();
	}

	function create(instant = false) {
		if (tip || !text) return;
		if (!shaderSettings.tooltipsEnabled) return;

		tip = document.createElement('div');
		tip.className = 'custom-tooltip';
		tip.setAttribute('role', 'tooltip');
		tip.innerHTML = `
      <div class="custom-tooltip__body">${escapeHtml(text)}</div>
      <div class="custom-tooltip__tail"></div>
    `;

		const parent = node.closest('.app-viewport') ?? document.body;
		parent.appendChild(tip);

		position();
		lastVisibleAt = performance.now();
		if (instant) return;

		tip.style.opacity = '0';
		tip.style.transform = 'scale(0.96)';
		raf = requestAnimationFrame(() => {
			raf = requestAnimationFrame(() => {
				if (!tip) return;
				tip.style.transition =
					'opacity 150ms var(--ease-out), transform 150ms var(--ease-out)';
				tip.style.opacity = '1';
				tip.style.transform = 'scale(1)';
			});
		});
	}

	function position() {
		if (!tip) return;
		const parent = tip.parentElement!;
		const pRect = parent.getBoundingClientRect();
		const nRect = node.getBoundingClientRect();

		const tipW = tip.offsetWidth || 100;
		const tipH = tip.offsetHeight || 48;

		let left = nRect.left - pRect.left + nRect.width / 2 - tipW / 2;
		const top = nRect.top - pRect.top - tipH - 6;

		left = Math.max(8, Math.min(left, pRect.width - tipW - 8));

		tip.style.left = `${left}px`;
		tip.style.top = `${top}px`;
	}

	function destroy() {
		cancelAnimationFrame(raf);
		clearTimeout(timer);
		timer = 0;
		if (tip) {
			lastVisibleAt = performance.now();
			tip.style.transition =
				'opacity 100ms var(--ease-out), transform 100ms var(--ease-out)';
			tip.style.opacity = '0';
			tip.style.transform = 'scale(0.96)';
			const el = tip;
			setTimeout(() => el.remove(), 110);
			tip = null;
		}
	}

	node.addEventListener('mouseenter', schedule);
	node.addEventListener('focus', handleFocus);
	node.addEventListener('mouseleave', destroy);
	node.addEventListener('blur', destroy);
	node.addEventListener('click', destroy);

	return {
		update(newText: string) {
			text = newText;
			if (tip) {
				const body = tip.querySelector('.custom-tooltip__body');
				if (body) body.textContent = newText;
				position();
			}
		},
		destroy() {
			destroy();
			node.removeEventListener('mouseenter', schedule);
			node.removeEventListener('focus', handleFocus);
			node.removeEventListener('mouseleave', destroy);
			node.removeEventListener('blur', destroy);
			node.removeEventListener('click', destroy);
		},
	};
}

function escapeHtml(str: string) {
	return str
		.replace(/&/g, '&amp;')
		.replace(/</g, '&lt;')
		.replace(/>/g, '&gt;')
		.replace(/"/g, '&quot;');
}
