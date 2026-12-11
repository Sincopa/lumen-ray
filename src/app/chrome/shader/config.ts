/** Approved Shader Lab preset; the center is normalized to the viewport. */
export const shaderConfig = {
	nucleiCount: 4,
	nucleiSize: 2.24,
	nucleiSpread: 1.25,
	deformation: 0.3,
	nucleiSpeed: 1.39,
	contourThickness: 0,
	contourContrast: 0.69,
	arcCoverage: 0.255,
	rayCount: 24,
	rayMinLength: 0.3,
	rayMaxLength: 1.55,
	rayThickness: 2.73,
	rayCurvature: 3,
	raySharpness: 0.76,
	rayGlow: 3.94,
	rayFadeSpeed: 0.85,
	rayMovementSpeed: 1,
	refraction: 4,
	domainWarp: 0.04,
	distortionScale: 2.07,
	globalGlow: 0.99,
	ambientGlow: 0.65,
	exposure: 1.6,
	contrast: 1.07,
	darkLevel: 0.32,
	animationSpeed: 0.8,
	idleColorA: '#4d4d4d',
	idleColorB: '#a8a8a8',
	colorA: '#666666',
	colorB: '#e0e0e0',
	transition: 0.9,
	seed: 731,
	debug: 0,
	centerX: 0.5,
	centerY: 0.5,
} as const;

/** GLSL uses window-width units with its origin at the top center. */
export function shaderCenter(width: number, height: number) {
	return {
		x: shaderConfig.centerX - 0.5,
		y: (height / Math.max(1, width)) * shaderConfig.centerY,
	};
}
