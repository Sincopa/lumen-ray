export function isTopModal(node: HTMLElement) {
	const dialogs = document.querySelectorAll('[aria-modal="true"]');
	return dialogs[dialogs.length - 1] === node;
}

/** Keep keyboard traversal inside the foremost dialog, including its footer. */
export function trapFocus(node: HTMLElement) {
	function handleKeydown(event: KeyboardEvent) {
		if (event.key !== 'Tab' || !isTopModal(node)) return;
		const focusable = Array.from(
			node.querySelectorAll<HTMLElement>(
				'button, input, select, textarea, a[href], [tabindex]',
			),
		).filter(
			(element) =>
				element.tabIndex >= 0 &&
				!element.matches(':disabled') &&
				!element.closest('[inert]') &&
				element.getClientRects().length > 0 &&
				getComputedStyle(element).visibility !== 'hidden',
		);
		const first = focusable[0];
		const last = focusable[focusable.length - 1];
		if (
			!first ||
			!node.contains(document.activeElement) ||
			(event.shiftKey && document.activeElement === first) ||
			(!event.shiftKey && document.activeElement === last)
		) {
			event.preventDefault();
			((event.shiftKey ? last : first) ?? node).focus();
		}
	}
	window.addEventListener('keydown', handleKeydown);
	return {
		destroy() {
			window.removeEventListener('keydown', handleKeydown);
		},
	};
}
