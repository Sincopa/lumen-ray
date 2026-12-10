export function hex(c: string) {
	return [
		parseInt(c.slice(1, 3), 16) / 255,
		parseInt(c.slice(3, 5), 16) / 255,
		parseInt(c.slice(5, 7), 16) / 255,
	];
}
export function smooth(a: number, b: number, x: number) {
	const t = Math.max(0, Math.min(1, (x - a) / (b - a)));
	return t * t * (3 - 2 * t);
}
export function lerp(a: number, b: number, t: number) {
	return a + (b - a) * t;
}
export function rng(seed: number) {
	let x = seed >>> 0;
	return () => {
		x += 0x6d2b79f5;
		let t = x;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}
