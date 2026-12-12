import type { Snippet } from 'svelte';

export interface HeaderSlots {
	key: string;
	title: string;
	actions?: Snippet;
	popover?: Snippet;
	searchPlaceholder?: string;
	hidden?: boolean;
}

class TabHeader {
	slots = $state<HeaderSlots | null>(null);
	query = $state('');
	#owner: object | null = null;

	claim(owner: object, slots: HeaderSlots) {
		if (this.#owner !== owner) {
			this.#owner = owner;
			this.query = '';
		}
		this.slots = slots;
	}

	release(owner: object) {
		if (this.#owner !== owner) return;
		this.#owner = null;
		this.slots = null;
		this.query = '';
	}
}

export const tabHeader = new TabHeader();
