import { shaderSettings } from '../../../lib/stores/shaderSettings.svelte';
import { isAndroid } from '../../../lib/platform';
import vsSource from './vertex.glsl?raw';
import fsSource from './fragment.glsl?raw';
import { shaderConfig, shaderCenter } from './config';
import { hex, lerp, smooth } from './math';
import { createLightScene } from './scene';

/** Owns GPU resources and frame scheduling; Svelte only supplies state changes. */
export function createBackgroundRenderer(
	canvas: HTMLCanvasElement,
	reportTone?: (tone: 'light' | 'dark') => void,
) {
	/** The field is soft light: phone GPUs render it at a fraction of the screen. */
	const MAX_DPR = isAndroid ? 0.6 : 1.0;
	const TONE_EVERY = isAndroid ? 90 : 15;
	const MAX_FPS = 30;

	let gl: WebGL2RenderingContext | null = null;
	let running = true;
	let reducedMotion = false;
	let mounted = false;
	let suspended = false;
	const onBackdropTone = reportTone;
	let lastFrame = 0;
	let frameId = 0;
	let program: WebGLProgram | null = null;
	let vao: WebGLVertexArrayObject | null = null;
	let uniforms: Record<string, WebGLUniformLocation> = {};
	let lost = false;

	// Logo area in CSS pixels of the window (header padding plus the wordmark).
	const LOGO_AREA = { x: 25, y: 24, w: 64, h: 24 };
	let backdropTone: 'light' | 'dark' = 'dark';
	let toneFrame = 0;
	let tonePixels = new Uint8Array(0);

	function setBackdropTone(tone: 'light' | 'dark') {
		if (tone === backdropTone) return;
		backdropTone = tone;
		onBackdropTone?.(tone);
	}

	/** Averages the brightness under the logo; the gap avoids flicker at the edge. */
	function sampleBackdropTone() {
		if (!gl || !onBackdropTone) return;
		const scale = canvas.width / Math.max(1, canvas.clientWidth);
		const w = Math.max(1, Math.round(LOGO_AREA.w * scale));
		const h = Math.max(1, Math.round(LOGO_AREA.h * scale));
		const x = Math.round(LOGO_AREA.x * scale);
		const y = canvas.height - Math.round(LOGO_AREA.y * scale) - h;
		if (x < 0 || y < 0 || x + w > canvas.width) return;
		if (tonePixels.length !== w * h * 4) tonePixels = new Uint8Array(w * h * 4);
		gl.readPixels(x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, tonePixels);
		let sum = 0;
		let count = 0;
		for (let i = 0; i < tonePixels.length; i += 16) {
			sum +=
				0.2126 * tonePixels[i] +
				0.7152 * tonePixels[i + 1] +
				0.0722 * tonePixels[i + 2];
			count++;
		}
		const brightness = sum / count / 255;
		if (brightness > 0.55) setBackdropTone('light');
		else if (brightness < 0.45) setBackdropTone('dark');
	}

	const config = shaderConfig;
	let lastTime = 0,
		time = 0,
		centerTime = 0,
		rayTime = 0,
		fadeTime = 0,
		colorMix = 0;
	let transitionFrom = 0,
		transitionElapsed = 0,
		transitionTarget = 0;
	const scene = createLightScene();
	const { srcData, shapeData, rayData, metaData, rootData } = scene;

	// These settings stay constant for the lifetime of a WebGL program.
	const staticUniformKeys = [
		'deformation',
		'contourThickness',
		'contourContrast',
		'arcCoverage',
		'rayThickness',
		'rayCurvature',
		'raySharpness',
		'rayGlow',
		'refraction',
		'domainWarp',
		'distortionScale',
		'globalGlow',
		'ambientGlow',
		'contrast',
		'darkLevel',
	] as const;

	const colorCurrent = {
		idleColorA: hex(shaderSettings.idleColorA),
		idleColorB: hex(shaderSettings.idleColorB),
		colorA: hex(shaderSettings.colorA),
		colorB: hex(shaderSettings.colorB),
	};

	const colorUniforms = {
		idleColorA: 'uIdleColorA',
		idleColorB: 'uIdleColorB',
		colorA: 'uColorA',
		colorB: 'uColorB',
	} as const;
	const colorKeys = Object.keys(colorUniforms) as Array<
		keyof typeof colorUniforms
	>;
	const colorHex = {
		idleColorA: shaderSettings.idleColorA,
		idleColorB: shaderSettings.idleColorB,
		colorA: shaderSettings.colorA,
		colorB: shaderSettings.colorB,
	};
	const colorTargets = {
		idleColorA: [...colorCurrent.idleColorA],
		idleColorB: [...colorCurrent.idleColorB],
		colorA: [...colorCurrent.colorA],
		colorB: [...colorCurrent.colorB],
	};

	function compileShader(type: number, source: string) {
		if (!gl) return null;
		const s = gl.createShader(type)!;
		gl.shaderSource(s, source.trim());
		gl.compileShader(s);
		if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
			console.error(gl.getShaderInfoLog(s));
			gl.deleteShader(s);
			return null;
		}
		return s;
	}

	function initGL() {
		if (!canvas) return false;
		gl = canvas.getContext('webgl2', {
			alpha: false,
			antialias: false,
			depth: false,
			stencil: false,
			powerPreference: 'low-power',
		});
		if (!gl) return false;

		const vs = compileShader(gl.VERTEX_SHADER, vsSource);
		const fs = compileShader(gl.FRAGMENT_SHADER, fsSource);
		if (!vs || !fs) return false;

		program = gl.createProgram()!;
		gl.attachShader(program, vs);
		gl.attachShader(program, fs);
		gl.linkProgram(program);
		gl.deleteShader(vs);
		gl.deleteShader(fs);

		if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
			console.error(gl.getProgramInfoLog(program));
			return false;
		}

		gl.useProgram(program);
		vao = gl.createVertexArray();
		gl.bindVertexArray(vao);

		uniforms = {};
		const count = gl.getProgramParameter(program, gl.ACTIVE_UNIFORMS);
		for (let i = 0; i < count; i++) {
			const info = gl.getActiveUniform(program, i)!;
			uniforms[info.name.replace('[0]', '')] = gl.getUniformLocation(
				program,
				info.name,
			)!;
		}

		gl.uniform1i(uniforms.uNucleiCount, config.nucleiCount);
		gl.uniform1i(uniforms.uRayCount, config.rayCount);
		gl.uniform1i(uniforms.uDebug, config.debug);
		for (const key of staticUniformKeys) {
			setFloat('u' + key[0].toUpperCase() + key.slice(1), config[key]);
		}

		gl.disable(gl.DEPTH_TEST);
		gl.disable(gl.BLEND);
		resize();
		return true;
	}

	function resize() {
		if (!gl || !canvas || lost) return;
		const dpr = Math.min(window.devicePixelRatio || 1, MAX_DPR);
		const w = Math.round(canvas.clientWidth * dpr);
		const h = Math.round(canvas.clientHeight * dpr);
		if (canvas.width !== w || canvas.height !== h) {
			canvas.width = w;
			canvas.height = h;
			gl.viewport(0, 0, w, h);
		}
	}

	function setFloat(name: string, val: number) {
		if (gl && uniforms[name] !== undefined) gl.uniform1f(uniforms[name], val);
	}

	function render(now: number) {
		frameId = 0;
		if (
			!running ||
			suspended ||
			lost ||
			!gl ||
			!program ||
			document.hidden ||
			!shaderSettings.enabled
		)
			return;
		// Android already paces frames to 30 (framePacing.ts); the margin keeps
		// a frame 33.3 ms after the last one from being skipped.
		if (now - lastFrame < 1000 / MAX_FPS - 4 && !reducedMotion) {
			frameId = requestAnimationFrame(render);
			return;
		}
		lastFrame = now;
		const dt = lastTime ? Math.min((now - lastTime) / 1000, 0.06) : 0;
		lastTime = now;

		const step = dt * config.animationSpeed * (1 + colorMix * 0.25);
		time += step;
		centerTime += step * config.nucleiSpeed;
		rayTime += step * config.rayMovementSpeed;
		fadeTime += step * config.rayFadeSpeed;

		if (transitionElapsed < config.transition) {
			transitionElapsed = Math.min(config.transition, transitionElapsed + dt);
			colorMix = lerp(
				transitionFrom,
				transitionTarget,
				smooth(0, config.transition, transitionElapsed),
			);
		}

		const center = shaderCenter(canvas.width, canvas.height);
		scene.update(time, centerTime, rayTime, fadeTime, center);

		gl.useProgram(program);
		gl.bindVertexArray(vao);
		gl.uniform2f(uniforms.uResolution, canvas.width, canvas.height);
		gl.uniform2f(uniforms.uCenter, center.x, center.y);
		setFloat('uTime', time);
		setFloat('uPlaying', colorMix);
		gl.uniform4fv(uniforms.uNuclei, srcData);
		gl.uniform4fv(uniforms.uShape, shapeData);
		gl.uniform4fv(uniforms.uRays, rayData);
		gl.uniform4fv(uniforms.uRayMeta, metaData);
		gl.uniform4fv(uniforms.uRayRoots, rootData);

		// Apply dynamically configured exposure from shaderSettings
		setFloat('uExposure', config.exposure * (shaderSettings.exposure / 1.6));

		// Parse a target only when its setting changes; keep the same easing.
		const mixVal = reducedMotion ? 1 : 1 - Math.exp(-dt * 6);
		for (const key of colorKeys) {
			const hexValue = shaderSettings[key];
			if (colorHex[key] !== hexValue) {
				colorHex[key] = hexValue;
				colorTargets[key] = hex(hexValue);
			}
			const current = colorCurrent[key];
			const target = colorTargets[key];
			for (let i = 0; i < 3; i++) {
				current[i] = lerp(current[i], target[i], mixVal);
			}
			gl.uniform3fv(uniforms[colorUniforms[key]], current);
		}

		gl.drawArrays(gl.TRIANGLES, 0, 3);
		// Read back right after drawing, about twice a second. readPixels stalls
		// the GPU pipeline, which phones feel: there it runs every three seconds.
		if (toneFrame++ % TONE_EVERY === 0) sampleBackdropTone();
		if (!reducedMotion) frameId = requestAnimationFrame(render);
	}

	function resume() {
		cancelAnimationFrame(frameId);
		lastTime = 0;
		lastFrame = 0;
		if (
			mounted &&
			!suspended &&
			!document.hidden &&
			shaderSettings.enabled &&
			!lost
		)
			frameId = requestAnimationFrame(render);
	}

	function update(active: boolean, pause: boolean) {
		suspended = pause;
		const target = active ? 1 : 0;
		if (target !== transitionTarget) {
			transitionFrom = colorMix;
			transitionTarget = target;
			transitionElapsed = 0;
		}
		if (reducedMotion) {
			colorMix = target;
			transitionElapsed = config.transition;
		}
		if (!shaderSettings.enabled) setBackdropTone('dark');
		resume();
	}

	mounted = true;
	const media = window.matchMedia('(prefers-reduced-motion: reduce)');
	reducedMotion = media.matches;
	if (initGL()) resume();
	const handleResize = () => {
		resize();
		resume();
	};
	const motionChange = () => {
		reducedMotion = media.matches;
		resume();
	};
	const contextLost = (event: Event) => {
		event.preventDefault();
		lost = true;
		cancelAnimationFrame(frameId);
	};
	const contextRestored = () => {
		lost = false;
		if (initGL()) resume();
	};
	window.addEventListener('resize', handleResize);
	document.addEventListener('visibilitychange', resume);
	media.addEventListener('change', motionChange);
	canvas.addEventListener('webglcontextlost', contextLost);
	canvas.addEventListener('webglcontextrestored', contextRestored);
	const destroy = () => {
		mounted = false;
		running = false;
		cancelAnimationFrame(frameId);
		window.removeEventListener('resize', handleResize);
		document.removeEventListener('visibilitychange', resume);
		media.removeEventListener('change', motionChange);
		canvas.removeEventListener('webglcontextlost', contextLost);
		canvas.removeEventListener('webglcontextrestored', contextRestored);
		if (gl) {
			gl.deleteVertexArray(vao);
			gl.deleteProgram(program);
		}
	};

	return { update, destroy };
}
