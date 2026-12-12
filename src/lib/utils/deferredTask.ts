/**
 * Coalesce repeated requests into one pending callback.
 * @returns A scheduler and a cancel function scoped to this instance.
 * @example
 * const task = createDeferredTask();
 * task.schedule(refresh, 200);
 * task.cancel();
 */
export function createDeferredTask() {
	let timer: ReturnType<typeof setTimeout> | undefined;

	function cancel() {
		clearTimeout(timer);
		timer = undefined;
	}

	return {
		cancel,
		schedule(callback: () => void, delay: number) {
			cancel();
			timer = setTimeout(() => {
				timer = undefined;
				callback();
			}, delay);
		},
	};
}
