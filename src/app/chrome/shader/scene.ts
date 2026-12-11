import { shaderConfig as config } from './config';
import { lerp, smooth, rng } from './math';

/** Reuses typed arrays and scratch storage while solving membrane-bound ray roots. */
export function createLightScene() {
	let time = 0;
	let nuclei: ReturnType<typeof makeScene>['nuclei'] = [],
		filaments: ReturnType<typeof makeScene>['filaments'] = [];
	// Upload only active sources and rays; GLSL ignores the unused array slots.
	const srcData = new Float32Array(config.nucleiCount * 4),
		shapeData = new Float32Array(config.nucleiCount * 4),
		rayData = new Float32Array(config.rayCount * 4),
		metaData = new Float32Array(config.rayCount * 4),
		rootData = new Float32Array(config.rayCount * 4);
	const pressureScratch = new Float64Array(6),
		rotationData = new Float64Array(12);
	const centerDistances = new Float64Array(6);
	const sourceTints = new Float64Array(6);
	const arcDirections = new Float64Array(12);
	function makeScene(seed: number) {
		const random = rng(seed),
			r = (a: number, b: number) => lerp(a, b, random());
		const anchors = [
			[-0.135, -0.09],
			[0.11, 0.07],
			[-0.07, 0.19],
			[0.16, -0.15],
			[-0.19, 0.08],
			[0.015, -0.23],
		];
		const radii = [0.172, 0.177, 0.112, 0.117, 0.1, 0.11];
		const ns = anchors.map((a, i) => ({
			x: a[0] + r(-0.012, 0.012),
			y: a[1] + r(-0.012, 0.012),
			radius: radii[i] * r(0.93, 1.07),
			phase: r(0, Math.PI * 2),
			phase2: r(0, Math.PI * 2),
			speed: r(0.7, 1.3),
			stretch: r(0.84, 1.16),
			angle: r(-1, 1),
			life: r(0.1, 2.8),
		}));
		// Stratified, unequal emission sites, not a uniformly spaced sunburst.
		const rs = Array.from({ length: 64 }, (_, j) => ({
			angle: ((j * 2.39996323 + r(-0.38, 0.38)) % (2 * Math.PI)) - Math.PI,
			length: Math.pow(r(0, 1), 1.1),
			width: j % 4 === 0 ? r(0.1, 0.3) : r(0.65, 1.45),
			brightness: r(0.6, 1.25),
			bend: r(-0.65, 0.65),
			phase: r(0, Math.PI * 2),
			speed: r(0.55, 1.25),
			spread: r(0, 1),
		}));
		return { nuclei: ns, filaments: rs };
	}
	// Analytic optical surface in the same coordinates as GLSL surface().
	function surfaceDistance(x: number, y: number, i: number) {
		const k = i * 4,
			cs = rotationData[i * 2],
			sn = rotationData[i * 2 + 1];
		const dx = x - srcData[k],
			dy = y - srcData[k + 1],
			r = srcData[k + 2];
		let vx = (cs * dx + sn * dy) / shapeData[k + 1];
		const vy = (-sn * dx + cs * dy) * shapeData[k + 1],
			phase = shapeData[k + 2];
		vx +=
			r *
			0.27 *
			config.deformation *
			Math.sin((vy / Math.max(r, 0.02)) * 2.5 + phase + time * 0.13);
		const fold =
			Math.sin(vx * 13 + phase + time * 0.19) *
			Math.cos(vy * 11 - phase * 0.7 - time * 0.14);
		let pressure = 0;
		for (let j = 0; j < config.nucleiCount; j++) {
			if (i === j) continue;
			const o = j * 4,
				ex = x - srcData[o],
				ey = y - srcData[o + 1],
				rr = srcData[o + 2];
			pressure +=
				rr *
				Math.exp(-(ex * ex + ey * ey) / (rr * rr * 0.85 + 0.0001)) *
				srcData[o + 3];
		}
		return (
			Math.hypot(vx, vy) -
			r * (1 + 0.22 * config.deformation * fold) -
			pressure * 0.14 * config.refraction +
			(1 - srcData[k + 3]) ** 2 * 0.085
		);
	}
	function arcLight(x: number, y: number, i: number) {
		const k = i * 4,
			phase = shapeData[k + 2];
		const direction =
			((x - srcData[k]) * arcDirections[i * 2] +
				(y - srcData[k + 1]) * arcDirections[i * 2 + 1]) /
			Math.max(srcData[k + 2], 0.02);
		const light =
			0.51 +
			0.37 * direction +
			0.16 * Math.sin(x * 13 - y * 9 + phase - time * 0.15);
		return smooth(
			1 - config.arcCoverage - 0.24,
			1 - config.arcCoverage + 0.2,
			light,
		);
	}
	function fieldDistance(x: number, y: number) {
		// Evaluate the neighbour potential once per point, shared by all surfaces.
		let pressure = 0;
		for (let i = 0; i < config.nucleiCount; i++) {
			const k = i * 4,
				x0 = x - srcData[k],
				y0 = y - srcData[k + 1],
				r = srcData[k + 2];
			pressureScratch[i] =
				r *
				Math.exp(-(x0 * x0 + y0 * y0) / (r * r * 0.85 + 0.0001)) *
				srcData[k + 3];
			pressure += pressureScratch[i];
		}
		let field = 4;
		for (let i = 0; i < config.nucleiCount; i++) {
			const k = i * 4,
				cs = rotationData[i * 2],
				sn = rotationData[i * 2 + 1];
			const dx = x - srcData[k],
				dy = y - srcData[k + 1],
				r = srcData[k + 2];
			let vx = (cs * dx + sn * dy) / shapeData[k + 1];
			const vy = (-sn * dx + cs * dy) * shapeData[k + 1],
				phase = shapeData[k + 2];
			vx +=
				r *
				0.27 *
				config.deformation *
				Math.sin((vy / Math.max(r, 0.02)) * 2.5 + phase + time * 0.13);
			const fold =
				Math.sin(vx * 13 + phase + time * 0.19) *
				Math.cos(vy * 11 - phase * 0.7 - time * 0.14);
			const d =
				Math.hypot(vx, vy) -
				r * (1 + 0.22 * config.deformation * fold) -
				(pressure - pressureScratch[i]) * 0.14 * config.refraction +
				(1 - srcData[k + 3]) ** 2 * 0.085;
			const h = Math.max(0.05 - Math.abs(field - d), 0) / 0.05;
			field = Math.min(field, d) - h * h * 0.0125;
		}
		return field;
	}
	function update(
		nextTime: number,
		centerTime: number,
		rayTime: number,
		fadeTime: number,
		center: { x: number; y: number },
	) {
		time = nextTime;
		const t = centerTime,
			rt = rayTime,
			ft = fadeTime;
		const cx =
				center.x + 0.025 * Math.sin(t * 0.17) + 0.02 * Math.sin(t * 0.083),
			cy = center.y + 0.045 * Math.sin(t * 0.14 + 0.3);
		const turn = 0.24 * Math.sin(t * 0.12),
			cs = Math.cos(turn),
			sn = Math.sin(turn);
		for (let i = 0; i < config.nucleiCount; i++) {
			const n = nuclei[i],
				p = n.phase,
				v = t * n.speed;
			const life =
				i < 2 ? 1 : smooth(-0.98, -0.16, Math.sin(v * 0.21 + n.life));
			const radius =
				n.radius *
				config.nucleiSize *
				(0.93 + 0.07 * Math.sin(v * 0.38 + p)) *
				(0.62 + 0.38 * life);
			const ox =
				(n.x +
					0.038 * Math.sin(v * 0.29 + p) +
					0.016 * Math.sin(v * 0.47 + n.phase2)) *
				config.nucleiSpread;
			const oy =
				(n.y + 0.034 * Math.cos(v * 0.26 + n.phase2)) * config.nucleiSpread;
			const offset = i * 4;
			srcData[offset] = cx + cs * ox - sn * oy;
			srcData[offset + 1] = cy + sn * ox + cs * oy;
			srcData[offset + 2] = radius;
			srcData[offset + 3] = life;
			shapeData[offset] = n.angle + 0.38 * Math.sin(v * 0.24 + p);
			shapeData[offset + 1] = n.stretch + 0.13 * Math.sin(v * 0.27 + p);
			shapeData[offset + 2] = p + 0.16 * Math.sin(v * 0.17);
			shapeData[offset + 3] = i * 0.7;
		}
		for (let i = 0; i < config.nucleiCount; i++) {
			rotationData[i * 2] = Math.cos(shapeData[i * 4]);
			rotationData[i * 2 + 1] = Math.sin(shapeData[i * 4]);
		}
		// Each source is shared by several rays. Cache frame-invariant values.
		for (let i = 0; i < config.nucleiCount; i++) {
			const offset = i * 4;
			const phase = shapeData[offset + 2];
			centerDistances[i] = surfaceDistance(
				srcData[offset],
				srcData[offset + 1],
				i,
			);
			sourceTints[i] = smooth(
				0.1,
				0.9,
				0.5 + 0.5 * Math.sin(phase + time * 0.047),
			);
			arcDirections[i * 2] = Math.cos(phase + time * 0.1);
			arcDirections[i * 2 + 1] = Math.sin(phase + time * 0.1);
		}
		for (let j = 0; j < config.rayCount; j++) {
			const r = filaments[j],
				i = j % config.nucleiCount,
				k = i * 4;
			const life = smooth(-0.86, 0.3, Math.sin(ft * 0.28 * r.speed + r.phase));
			const angle =
				r.angle +
				0.24 * Math.sin(rt * 0.25 * r.speed + r.phase) +
				0.07 * Math.sin(rt * 0.41 + r.phase * 2);
			const len =
					lerp(config.rayMinLength, config.rayMaxLength, r.length) *
					(0.65 + 0.35 * life),
				width = r.width;
			let strength = r.brightness * life * srcData[k + 3];

			const dx = Math.cos(angle),
				dy = Math.sin(angle);
			let lo = 0,
				hi = srcData[k + 2] * 2.8 + 0.06;
			strength *= smooth(0, 0.025, -centerDistances[i]);
			// Follow one labelled membrane through merges/splits. 16 iterations
			// keep root quantization well below a display pixel even at DPR 2.
			for (let n = 0; n < 16; n++) {
				const mid = (lo + hi) * 0.5;
				if (
					surfaceDistance(srcData[k] + dx * mid, srcData[k + 1] + dy * mid, i) >
					0
				)
					hi = mid;
				else lo = mid;
			}
			const distance = (lo + hi) * 0.5,
				x = srcData[k] + dx * distance,
				y = srcData[k + 1] + dy * distance;
			const e = 0.0005,
				gx = surfaceDistance(x + e, y, i) - surfaceDistance(x - e, y, i),
				gy = surfaceDistance(x, y + e, i) - surfaceDistance(x, y - e, i);
			const norm = Math.hypot(gx, gy) || 1;
			strength *= smooth(0.06, 0.32, norm / (2 * e));
			let light = 0,
				tint = 0,
				weight = 0;
			const field = fieldDistance(x, y);
			for (let n = 0; n < config.nucleiCount; n++) {
				const w =
					Math.exp(-Math.max(surfaceDistance(x, y, n) - field, 0) * 32) *
					srcData[n * 4 + 3];
				light += arcLight(x, y, n) * w;
				tint += sourceTints[n] * w;
				weight += w;
			}
			const emission = 0.18 + (0.82 * light) / Math.max(weight, 0.001);
			const energy = strength * emission;
			const offset = j * 4;
			rayData[offset] = angle;
			rayData[offset + 1] = len;
			rayData[offset + 2] = width;
			rayData[offset + 3] = energy;
			metaData[offset] = tint / Math.max(weight, 0.001);
			metaData[offset + 1] = r.bend + 0.16 * Math.sin(rt * 0.19 + r.phase);
			metaData[offset + 2] = r.phase;
			metaData[offset + 3] = r.spread;
			rootData[offset] = x;
			rootData[offset + 1] = y;
			rootData[offset + 2] = gx / norm;
			rootData[offset + 3] = gy / norm;
		}
	}

	({ nuclei, filaments } = makeScene(config.seed));
	return { srcData, shapeData, rayData, metaData, rootData, update };
}
