export function paceAnimationFrames(fps = 30) {
	const native = window.requestAnimationFrame.bind(window);
	const defer = 1000 / fps - 1000 / 60 / 2;
	let queue = new Map<number, FrameRequestCallback>();
	let nextId = 1;
	let scheduled = false;
	let lastFrame = -Infinity;

	const flush = (time: number) => {
		scheduled = false;
		lastFrame = performance.now();
		const callbacks = queue;
		queue = new Map();
		for (const callback of callbacks.values()) callback(time);
	};

	const schedule = () => {
		if (scheduled) return;
		scheduled = true;
		const since = performance.now() - lastFrame;
		if (since < defer) window.setTimeout(() => native(flush), defer - since);
		else native(flush);
	};

	window.requestAnimationFrame = (callback) => {
		const id = nextId++;
		queue.set(id, callback);
		schedule();
		return id;
	};

	window.cancelAnimationFrame = (id) => {
		queue.delete(id);
	};
}
