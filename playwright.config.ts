import { defineConfig } from '@playwright/test';

// Keep UI checks isolated from other local Vite projects.
const port = Number(process.env.LUMEN_UI_TEST_PORT ?? 5186);

export default defineConfig({
	testDir: './tests/ui',
	workers: 1,
	use: {
		baseURL: `http://127.0.0.1:${port}`,
		viewport: { width: 390, height: 700 },
		deviceScaleFactor: 1,
		launchOptions: {
			channel: process.platform === 'win32' ? 'msedge' : 'chromium',
		},
		trace: 'retain-on-failure',
	},
	webServer: {
		command: `npm run dev -- --host 127.0.0.1 --port ${port} --strictPort`,
		url: `http://127.0.0.1:${port}`,
		reuseExistingServer: false,
	},
});
