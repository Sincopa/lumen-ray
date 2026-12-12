const SCROLLS = /^(auto|scroll|overlay)$/;

type Axis = 'x' | 'y';

export function canScroll(el: Element, axis: Axis, delta: number): boolean {
	const style = getComputedStyle(el);
	if (!SCROLLS.test(axis === 'y' ? style.overflowY : style.overflowX)) {
		return false;
	}
	const position = axis === 'y' ? el.scrollTop : el.scrollLeft;
	const room =
		axis === 'y'
			? el.scrollHeight - el.clientHeight
			: el.scrollWidth - el.clientWidth;
	if (room <= 0) return false;
	return delta > 0 ? position < room - 0.5 : position > 0.5;
}

export function scrollerFor(
	start: EventTarget | null,
	axis: Axis,
	delta: number,
): Element | null {
	let el = start instanceof Element ? start : null;
	while (el && el !== document.documentElement) {
		if (canScroll(el, axis, delta)) return el;
		el = el.parentElement;
	}
	return null;
}

function pixels(event: WheelEvent, delta: number) {
	if (event.deltaMode === WheelEvent.DOM_DELTA_LINE) return delta * 16;
	if (event.deltaMode === WheelEvent.DOM_DELTA_PAGE) {
		return delta * window.innerHeight;
	}
	return delta;
}

export function installWheelScroll(): () => void {
	const onWheel = (event: WheelEvent) => {
		if (event.defaultPrevented || event.ctrlKey) return;
		const dy = pixels(event, event.deltaY);
		const dx = pixels(event, event.deltaX);
		let moved = false;
		const vertical = dy !== 0 && scrollerFor(event.target, 'y', dy);
		if (vertical) {
			vertical.scrollTop += dy;
			moved = true;
		}
		const horizontal = dx !== 0 && scrollerFor(event.target, 'x', dx);
		if (horizontal) {
			horizontal.scrollLeft += dx;
			moved = true;
		}
		if (moved) event.preventDefault();
	};
	window.addEventListener('wheel', onWheel, { passive: false });
	return () => window.removeEventListener('wheel', onWheel);
}
