import { defineConfig } from '@playwright/test';

export default defineConfig({
	testDir: './tests/ui',
	workers: 1,
	use: {
		baseURL: 'http://127.0.0.1:5173',
		viewport: { width: 390, height: 700 },
		deviceScaleFactor: 1,
		launchOptions: {
			channel: process.platform === 'win32' ? 'msedge' : 'chromium',
		},
		trace: 'retain-on-failure',
	},
	webServer: {
		command: 'npm run dev -- --host 127.0.0.1 --port 5173 --strictPort',
		url: 'http://127.0.0.1:5173',
		reuseExistingServer: !process.env.CI,
	},
});
