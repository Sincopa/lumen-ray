import { cubicOut, quintOut } from 'svelte/easing';
import type { TransitionConfig } from 'svelte/transition';
import { isAndroid } from './platform';

export const easeOut = quintOut;

export function spring(damping: number, response: number, span: number) {
	const omega = (2 * Math.PI) / response;
	if (damping >= 1) {
		return (t: number) => {
			if (t >= 1) return 1;
			const x = omega * t * span;
			return 1 - Math.exp(-x) * (1 + x);
		};
	}
	const damped = omega * Math.sqrt(1 - damping * damping);
	return (t: number) => {
		if (t >= 1) return 1;
		const time = t * span;
		return (
			1 -
			Math.exp(-damping * omega * time) *
				(Math.cos(damped * time) +
					((damping * omega) / damped) * Math.sin(damped * time))
		);
	};
}

export const smooth = spring(1, 0.32, 0.42);
export const springOut = spring(0.78, 0.36, 0.52);

function blur(px: number) {
	return isAndroid ? '' : `filter: blur(${px.toFixed(2)}px);`;
}

function reduced() {
	return (
		typeof matchMedia === 'function' &&
		matchMedia('(prefers-reduced-motion: reduce)').matches
	);
}

function fadeOnly(duration = 120): TransitionConfig {
	return { duration, css: (t) => `opacity: ${t}` };
}

type Direction = { direction?: 'in' | 'out' | 'both' };

function leaving(options?: Direction) {
	return options?.direction === 'out';
}

function pinned(node: Element) {
	const el = node as HTMLElement;
	return (
		`position: absolute; top: ${el.offsetTop}px; left: ${el.offsetLeft}px;` +
		`width: ${el.offsetWidth}px; height: ${el.offsetHeight}px; margin: 0;`
	);
}

export function screen(
	_node: Element,
	{ dir = 1, distance = 20, duration = 420, delay = 0 } = {},
): TransitionConfig {
	if (reduced()) return fadeOnly(160);
	return {
		delay,
		duration,
		easing: smooth,
		css: (t, u) =>
			`opacity: ${Math.min(1, t * 1.6)}; transform: translateX(${(u * dir * distance).toFixed(2)}px)`,
	};
}

export function screenOut(
	node: Element,
	{ dir = 1, distance = 12, duration = 200, pin = false } = {},
): TransitionConfig {
	const place = pin ? pinned(node) : '';
	if (reduced()) {
		return { duration: 120, css: (t) => `${place} opacity: ${t}` };
	}
	return {
		duration,
		easing: cubicOut,
		css: (t, u) =>
			`${place} pointer-events: none; opacity: ${t};` +
			`transform: translateX(${(-u * dir * distance).toFixed(2)}px)`,
	};
}

export function rise(
	_node: Element,
	{ y = 10, duration = 260, delay = 0 } = {},
	options?: Direction,
): TransitionConfig {
	if (reduced()) return fadeOnly();
	const out = leaving(options);
	return {
		delay,
		duration: out ? Math.min(duration, 180) : duration,
		easing: out ? cubicOut : smooth,
		css: (t, u) =>
			`opacity: ${out ? t : Math.min(1, t * 1.4)}; transform: translateY(${(u * y).toFixed(2)}px)`,
	};
}

export function pop(
	_node: Element,
	{ start = 0.94, duration = 220, delay = 0 } = {},
	options?: Direction,
): TransitionConfig {
	if (reduced()) return fadeOnly();
	const out = leaving(options);
	return {
		delay,
		duration,
		easing: out ? cubicOut : smooth,
		css: (t, u) =>
			`opacity: ${out ? t : Math.min(1, t * 1.5)}; transform: scale(${1 - u * (1 - start)})`,
	};
}

export function reveal(
	node: Element,
	{ duration = 240 } = {},
): TransitionConfig {
	if (reduced()) return fadeOnly();
	const style = getComputedStyle(node);
	const height = parseFloat(style.height);
	const paddingTop = parseFloat(style.paddingTop);
	const paddingBottom = parseFloat(style.paddingBottom);
	const marginTop = parseFloat(style.marginTop);
	const marginBottom = parseFloat(style.marginBottom);
	return {
		duration,
		easing: easeOut,
		css: (t) =>
			`overflow: hidden; opacity: ${Math.max(0, t * 1.4 - 0.4)};` +
			`height: ${t * height}px; padding-top: ${t * paddingTop}px;` +
			`padding-bottom: ${t * paddingBottom}px; margin-top: ${t * marginTop}px;` +
			`margin-bottom: ${t * marginBottom}px;`,
	};
}

export function morphIn(
	_node: Element,
	{ duration = 340, delay = 60 } = {},
): TransitionConfig {
	if (reduced()) return fadeOnly();
	return {
		delay,
		duration,
		easing: smooth,
		css: (t, u) =>
			`opacity: ${Math.min(1, t * 1.5)}; ${blur(u * 6)}` +
			`transform: scale(${0.94 + 0.06 * t})`,
	};
}

export function morphOut(
	_node: Element,
	{ duration = 180 } = {},
): TransitionConfig {
	if (reduced()) return fadeOnly(100);
	return {
		duration,
		easing: cubicOut,
		css: (t, u) =>
			`opacity: ${t}; ${blur(u * 6)} transform: scale(${1 - u * 0.04})`,
	};
}

export function morphGrow(
	_node: Element,
	{ duration = 460, delay = 40 } = {},
): TransitionConfig {
	if (reduced()) return fadeOnly();
	return {
		delay,
		duration,
		easing: smooth,
		css: (t, u) =>
			`clip-path: inset(-4px ${(u * 100).toFixed(2)}% -4px -4px round 999px);` +
			`opacity: ${Math.min(1, t * 2)}; ${blur(u * 6)}`,
	};
}

export function morphWidth(
	node: Element,
	{ duration = 520 } = {},
	options?: Direction,
): TransitionConfig {
	if (reduced()) return fadeOnly();
	const width = (node as HTMLElement).offsetWidth;
	const style = getComputedStyle(node);
	const paddingLeft = parseFloat(style.paddingLeft);
	const paddingRight = parseFloat(style.paddingRight);
	const out = leaving(options);
	return {
		duration: out ? 260 : duration,
		easing: out ? cubicOut : springOut,
		css: (t, u) =>
			`width: ${Math.max(0, t) * width}px; padding-left: ${Math.max(0, t) * paddingLeft}px;` +
			`padding-right: ${Math.max(0, t) * paddingRight}px;` +
			`opacity: ${Math.min(1, Math.max(0, t) * 1.4)};` +
			`${blur(Math.max(0, u) * 6)} transform: scale(${0.7 + 0.3 * Math.min(1, t)})`,
	};
}

export function swap(
	_node: Element,
	{ y = 6, duration = 220 } = {},
	options?: Direction,
): TransitionConfig {
	if (reduced()) return fadeOnly(100);
	const out = leaving(options);
	return {
		duration: out ? 160 : duration,
		easing: out ? cubicOut : smooth,
		css: (t, u) =>
			`opacity: ${out ? t : Math.min(1, t * 1.4)}; transform: translateY(${(u * y).toFixed(2)}px); ${blur(u * 2)}`,
	};
}
